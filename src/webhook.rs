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

use crate::{github::PullRequest, github_app::Installation, review::Reviewer};

const MAX_WEBHOOK_BYTES: usize = 1024 * 1024;
const MAX_ACTIVE_REVIEWS: usize = 8;
const RECENT_REVIEWS: usize = 256;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct WebhookState {
    secret: Arc<[u8]>,
    reviewer: Reviewer,
    jobs: Arc<Mutex<ReviewJobs>>,
}

#[derive(Default)]
struct ReviewJobs {
    active: HashSet<PullRequest>,
    posted: VecDeque<PullRequest>,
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

impl WebhookState {
    pub fn new(secret: String, reviewer: Reviewer) -> Self {
        Self {
            secret: secret.into_bytes().into(),
            reviewer,
            jobs: Arc::new(Mutex::new(ReviewJobs::default())),
        }
    }
}

pub fn router(state: WebhookState) -> Router {
    Router::new()
        .route("/webhook", post(handle_webhook))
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

    if !headers
        .get("x-github-event")
        .is_some_and(|value| value == "pull_request")
    {
        return StatusCode::OK;
    }
    let Ok(action) = serde_json::from_slice::<EventAction>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    if !matches!(action.action.as_str(), "opened" | "synchronize") {
        return StatusCode::OK;
    }

    let Some(pr) = serde_json::from_slice::<PullEvent>(&body)
        .ok()
        .and_then(PullEvent::into_target)
    else {
        return StatusCode::BAD_REQUEST;
    };

    {
        let mut jobs = state.jobs.lock().expect("review jobs lock");
        if jobs.active.contains(&pr) || jobs.posted.contains(&pr) {
            return StatusCode::OK;
        }
        if jobs.active.len() >= MAX_ACTIVE_REVIEWS {
            tracing::warn!(repo = %pr.repo, pr = pr.number, "review worker capacity reached");
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        jobs.active.insert(pr.clone());
    }

    tokio::spawn(async move {
        let result = state.reviewer.review_and_post(&pr).await;
        match &result {
            Ok(true) => {
                tracing::info!(repo = %pr.repo, pr = pr.number, sha = %pr.head_sha, "review comment posted")
            }
            Ok(false) => {
                tracing::info!(repo = %pr.repo, pr = pr.number, sha = %pr.head_sha, "skipped closed or superseded PR")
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
            jobs.posted.push_back(pr);
        }
    });

    StatusCode::ACCEPTED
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

        let installation = match self.installation {
            Some(WebhookInstallation { id }) => {
                let repository_id = self.repository.id.filter(|&id| id > 0)?;
                if id == 0 {
                    return None;
                }
                Some(Installation { id, repository_id })
            }
            None => None,
        };

        Some(PullRequest {
            repo: repo.to_ascii_lowercase(),
            number: self.number,
            head_sha: head_sha.to_ascii_lowercase(),
            installation,
        })
    }
}

fn valid_repository_segment(segment: &str) -> bool {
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
