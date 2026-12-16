use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;

use crate::{
    admin,
    chat::{ChatRequest, review_command},
    github::PullRequest,
    github_app::Installation,
    review::Reviewer,
    state::Access,
};

const MAX_WEBHOOK_BYTES: usize = 1024 * 1024;
const MAX_ACTIVE_REVIEWS: usize = 8;
const RECENT_REVIEWS: usize = 256;
const TRUSTED_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct WebhookState {
    secret: Arc<[u8]>,
    admin_token: Option<Arc<[u8]>>,
    pub(crate) reviewer: Reviewer,
    jobs: Arc<Mutex<ReviewJobs>>,
}

#[derive(Default)]
struct ReviewJobs {
    active: HashSet<PullRequest>,
    posted: VecDeque<PullRequest>,
    active_chats: HashSet<u64>,
    answered: VecDeque<u64>,
}

enum Gate {
    Pass,
    Notify,
    Stop,
}

#[derive(Deserialize)]
struct EventAction {
    action: String,
}

#[derive(Deserialize)]
struct PullEvent {
    number: u64,
    repository: Repository,
    pull_request: PullDetails,
    installation: Option<WebhookInstallation>,
}

#[derive(Deserialize)]
struct Repository {
    id: Option<u64>,
    full_name: String,
}

#[derive(Deserialize)]
struct WebhookInstallation {
    id: u64,
}

#[derive(Deserialize)]
struct PullDetails {
    head: Head,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Deserialize)]
struct CommentEvent {
    action: String,
    repository: Repository,
    installation: Option<WebhookInstallation>,
    sender: Sender,
    comment: CommentPayload,
    issue: Option<IssuePayload>,
    pull_request: Option<PullNumber>,
}

#[derive(Deserialize)]
struct Sender {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct CommentPayload {
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    #[serde(default)]
    author_association: String,
    user: CommentUser,
}

#[derive(Deserialize)]
struct CommentUser {
    login: String,
}

#[derive(Deserialize)]
struct IssuePayload {
    number: u64,
    pull_request: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct PullNumber {
    number: u64,
}

#[derive(Deserialize)]
struct InstallationEvent {
    action: String,
    installation: InstallationAccount,
    #[serde(default)]
    repositories: Vec<InstalledRepository>,
}

#[derive(Deserialize)]
struct InstallationAccount {
    account: Account,
}

#[derive(Deserialize)]
struct Account {
    login: String,
}

#[derive(Deserialize)]
struct InstalledRepository {
    full_name: String,
}

impl WebhookState {
    pub fn new(secret: String, reviewer: Reviewer) -> Self {
        Self {
            secret: secret.into_bytes().into(),
            admin_token: None,
            reviewer,
            jobs: Arc::new(Mutex::new(ReviewJobs::default())),
        }
    }

    pub fn with_admin_token(mut self, token: Option<String>) -> Self {
        self.admin_token = token.map(|token| token.into_bytes().into());
        self
    }

    pub(crate) fn admin_token(&self) -> Option<&[u8]> {
        self.admin_token.as_deref()
    }
}

pub fn router(state: WebhookState) -> Router {
    Router::new()
        .route("/webhook", post(handle_webhook))
        .merge(admin::routes())
        .layer(DefaultBodyLimit::max(MAX_WEBHOOK_BYTES))
        .with_state(state)
}

async fn handle_webhook(
    State(state): State<WebhookState>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let signature = headers
        .get("x-hub-signature-256")
        .and_then(|value| value.to_str().ok());
    if !signature.is_some_and(|signature| verify_signature(&state.secret, &body, signature)) {
        return StatusCode::UNAUTHORIZED;
    }

    let event = headers
        .get("x-github-event")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    match event.as_str() {
        "pull_request" => handle_pull_request(state, &body),
        "pull_request_review_comment" | "issue_comment" => handle_comment(state, &event, &body),
        "installation" => handle_installation(state, &body),
        _ => StatusCode::OK,
    }
}

fn handle_pull_request(state: WebhookState, body: &[u8]) -> StatusCode {
    let Ok(action) = serde_json::from_slice::<EventAction>(body) else {
        return StatusCode::BAD_REQUEST;
    };
    if !matches!(action.action.as_str(), "opened" | "synchronize") {
        return StatusCode::OK;
    }

    let Some(pr) = serde_json::from_slice::<PullEvent>(body)
        .ok()
        .and_then(PullEvent::into_target)
    else {
        return StatusCode::BAD_REQUEST;
    };

    match gate(&state, &pr.repo) {
        Gate::Pass => {}
        Gate::Notify => {
            let reviewer = state.reviewer.clone();
            let pending = pr.clone();
            tokio::spawn(async move { reviewer.announce_pending(&pending).await });
            return StatusCode::OK;
        }
        Gate::Stop => return StatusCode::OK,
    }

    {
        let mut jobs = state.jobs.lock().expect("review jobs lock");
        if jobs.active.contains(&pr) || jobs.posted.contains(&pr) {
            return StatusCode::OK;
        }
        if jobs.active.len() + jobs.active_chats.len() >= MAX_ACTIVE_REVIEWS {
            tracing::warn!(repo = %pr.repo, pr = pr.number, "review worker capacity reached");
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        jobs.active.insert(pr.clone());
    }

    tokio::spawn(async move {
        run_review(&state, pr).await;
    });

    StatusCode::ACCEPTED
}

async fn run_review(state: &WebhookState, pr: PullRequest) -> bool {
    let result = state.reviewer.review_and_post(&pr).await;
    match &result {
        Ok(true) => {
            tracing::info!(repo = %pr.repo, pr = pr.number, sha = %pr.head_sha, "review posted")
        }
        Ok(false) => {
            tracing::info!(repo = %pr.repo, pr = pr.number, sha = %pr.head_sha, "review skipped")
        }
        Err(error) => {
            tracing::error!(repo = %pr.repo, pr = pr.number, sha = %pr.head_sha, error = %format!("{error:#}"), "review failed")
        }
    }
    let mut jobs = state.jobs.lock().expect("review jobs lock");
    jobs.active.remove(&pr);
    if matches!(result, Ok(true)) {
        if jobs.posted.len() == RECENT_REVIEWS {
            jobs.posted.pop_front();
        }
        jobs.posted.retain(|posted| posted != &pr);
        jobs.posted.push_back(pr);
    }
    matches!(result, Ok(true))
}

fn handle_comment(state: WebhookState, event: &str, body: &[u8]) -> StatusCode {
    let Ok(payload) = serde_json::from_slice::<CommentEvent>(body) else {
        return StatusCode::BAD_REQUEST;
    };
    let trusted = TRUSTED_ASSOCIATIONS.contains(&payload.comment.author_association.as_str());
    if payload.action != "created" || payload.sender.kind == "Bot" || !trusted {
        return StatusCode::OK;
    }

    let (number, thread_root) = if event == "issue_comment" {
        match payload.issue {
            Some(issue) if issue.pull_request.is_some() => (issue.number, None),
            _ => return StatusCode::OK,
        }
    } else {
        match (payload.pull_request, payload.comment.in_reply_to_id) {
            (Some(pull), Some(root)) => (pull.number, Some(root)),
            _ => return StatusCode::OK,
        }
    };

    let repo = payload.repository.full_name.to_ascii_lowercase();
    let Some((owner, name)) = repo.split_once('/') else {
        return StatusCode::BAD_REQUEST;
    };
    if number == 0 || !valid_repository_segment(owner) || !valid_repository_segment(name) {
        return StatusCode::BAD_REQUEST;
    }
    let Ok(installation) = resolve_installation(payload.installation, payload.repository.id) else {
        return StatusCode::BAD_REQUEST;
    };

    match gate(&state, &repo) {
        Gate::Pass => {}
        Gate::Notify => {
            let reviewer = state.reviewer.clone();
            let owner = owner.to_owned();
            let repo = repo.clone();
            tokio::spawn(async move { reviewer.notify_request(&owner, &repo).await });
            return StatusCode::OK;
        }
        Gate::Stop => return StatusCode::OK,
    }

    let request = ChatRequest {
        repo,
        number,
        comment_id: payload.comment.id,
        thread_root,
        author: payload.comment.user.login,
        body: payload.comment.body,
        installation,
    };
    {
        let mut jobs = state.jobs.lock().expect("review jobs lock");
        if jobs.active_chats.contains(&request.comment_id)
            || jobs.answered.contains(&request.comment_id)
        {
            return StatusCode::OK;
        }
        if jobs.active.len() + jobs.active_chats.len() >= MAX_ACTIVE_REVIEWS {
            tracing::warn!(repo = %request.repo, "reply worker capacity reached");
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        jobs.active_chats.insert(request.comment_id);
    }

    tokio::spawn(async move {
        let result = match (request.thread_root, review_command(&request.body)) {
            (None, Some(mention)) => rerun_review(&state, &request, mention).await,
            _ => state.reviewer.reply(&request).await,
        };
        match &result {
            Ok(true) => {
                tracing::info!(repo = %request.repo, pr = request.number, "comment request completed")
            }
            Ok(false) => {
                tracing::info!(repo = %request.repo, pr = request.number, "reply skipped")
            }
            Err(error) => {
                tracing::error!(repo = %request.repo, pr = request.number, error = %format!("{error:#}"), "reply failed")
            }
        }
        let mut jobs = state.jobs.lock().expect("review jobs lock");
        jobs.active_chats.remove(&request.comment_id);
        if !jobs.answered.contains(&request.comment_id) {
            if jobs.answered.len() == RECENT_REVIEWS {
                jobs.answered.pop_front();
            }
            jobs.answered.push_back(request.comment_id);
        }
    });

    StatusCode::ACCEPTED
}

async fn rerun_review(
    state: &WebhookState,
    request: &ChatRequest,
    mention: &str,
) -> anyhow::Result<bool> {
    let Some(pr) = state.reviewer.requested_review(request, mention).await? else {
        return Ok(false);
    };

    {
        let mut jobs = state.jobs.lock().expect("review jobs lock");
        if !jobs.active.insert(pr.clone()) {
            return Ok(false);
        }
        jobs.active_chats.remove(&request.comment_id);
        jobs.answered.push_back(request.comment_id);
        if jobs.answered.len() > RECENT_REVIEWS {
            jobs.answered.pop_front();
        }
    }

    Ok(run_review(state, pr).await)
}

fn handle_installation(state: WebhookState, body: &[u8]) -> StatusCode {
    let Ok(event) = serde_json::from_slice::<InstallationEvent>(body) else {
        return StatusCode::BAD_REQUEST;
    };
    if event.action != "created" {
        return StatusCode::OK;
    }

    let owner = event.installation.account.login.to_ascii_lowercase();
    if !valid_repository_segment(&owner) {
        return StatusCode::BAD_REQUEST;
    }
    let repository = event
        .repositories
        .first()
        .map_or_else(|| format!("{owner}/*"), |repo| repo.full_name.clone());
    if let Access::NewRequest = state.reviewer.store().check(&owner, &repository) {
        let reviewer = state.reviewer.clone();
        tokio::spawn(async move { reviewer.notify_request(&owner, &repository).await });
    }
    StatusCode::OK
}

fn gate(state: &WebhookState, repo: &str) -> Gate {
    let owner = repo.split('/').next().unwrap_or_default();
    match state.reviewer.store().check(owner, repo) {
        Access::Allowed => Gate::Pass,
        Access::NewRequest => Gate::Notify,
        Access::Pending | Access::Denied => Gate::Stop,
    }
}

fn resolve_installation(
    installation: Option<WebhookInstallation>,
    repository_id: Option<u64>,
) -> Result<Option<Installation>, ()> {
    let Some(WebhookInstallation { id }) = installation else {
        return Ok(None);
    };
    let repository_id = repository_id.filter(|&id| id > 0).ok_or(())?;
    if id == 0 {
        return Err(());
    }
    Ok(Some(Installation { id, repository_id }))
}

impl PullEvent {
    fn into_target(self) -> Option<PullRequest> {
        let repo = self.repository.full_name;
        let head_sha = self.pull_request.head.sha;
        let (owner, name) = repo.split_once('/')?;
        if self.number == 0
            || !valid_repository_segment(owner)
            || !valid_repository_segment(name)
            || !matches!(head_sha.len(), 40 | 64)
            || !head_sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }

        let installation = resolve_installation(self.installation, self.repository.id).ok()?;
        Some(PullRequest {
            repo: repo.to_ascii_lowercase(),
            number: self.number,
            head_sha: head_sha.to_ascii_lowercase(),
            installation,
        })
    }
}

pub(crate) fn valid_repository_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn verify_signature(secret: &[u8], body: &[u8], signature: &str) -> bool {
    let Some(digest) = signature.strip_prefix("sha256=") else {
        return false;
    };
    let mut expected = [0; 32];
    if hex::decode_to_slice(digest, &mut expected).is_err() {
        return false;
    }
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

#[cfg(test)]
mod tests;
