use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method, RequestBuilder, StatusCode, header, header::HeaderValue};
use serde::{Deserialize, Serialize};

use crate::github_app::{GitHubApp, Installation};

const MAX_FILES: usize = 40;
const MAX_PATCH_BYTES: usize = 4_000;
const MAX_DIFF_BYTES: usize = 24_000;

#[derive(Clone)]
pub struct GitHub {
    http: Client,
    auth: GitHubAuth,
    base_url: String,
}

#[derive(Clone)]
pub enum GitHubAuth {
    Pat(HeaderValue),
    App(GitHubApp),
}

pub struct GitHubSession<'a> {
    github: &'a GitHub,
    token: HeaderValue,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PullRequest {
    pub repo: String,
    pub number: u64,
    pub head_sha: String,
    pub installation: Option<Installation>,
}

#[derive(Deserialize)]
pub struct PullStatus {
    state: String,
    head: Head,
    pub changed_files: usize,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

impl PullStatus {
    pub fn matches(&self, pr: &PullRequest) -> bool {
        self.state == "open" && self.head.sha == pr.head_sha
    }
}

#[derive(Deserialize)]
struct ChangedFile {
    filename: String,
    status: String,
    patch: Option<String>,
}

#[derive(Serialize)]
pub struct ReviewDiff {
    pub total_files: usize,
    pub partial: bool,
    pub files: Vec<ReviewFile>,
}

#[derive(Serialize)]
pub struct ReviewFile {
    pub filename: String,
    status: String,
    patch: String,
    truncated: bool,
}

impl GitHub {
    pub fn new(http: Client, auth: GitHubAuth, base_url: &str) -> Self {
        Self {
            http,
            auth,
            base_url: base_url.to_owned(),
        }
    }

    pub async fn authenticate(&self, pr: &PullRequest) -> Result<GitHubSession<'_>> {
        let token = match (&self.auth, pr.installation) {
            (GitHubAuth::Pat(token), None) => token.clone(),
            (GitHubAuth::App(app), Some(installation)) => {
                app.installation_token(&self.http, &self.base_url, installation)
                    .await?
            }
            (GitHubAuth::App(_), None) => anyhow::bail!("GitHub App 웹훅에 설치 ID가 없습니다"),
            (GitHubAuth::Pat(_), Some(_)) => {
                anyhow::bail!("GitHub App 이벤트에는 app 인증 모드가 필요합니다")
            }
        };
        Ok(GitHubSession {
            github: self,
            token,
        })
    }
}

impl GitHubSession<'_> {
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.github
            .http
            .request(method, format!("{}{path}", self.github.base_url))
            .header(header::AUTHORIZATION, self.token.clone())
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
    }

    pub async fn pull_status(&self, pr: &PullRequest) -> Result<PullStatus> {
        self.request(
            Method::GET,
            &format!("/repos/{}/pulls/{}", pr.repo, pr.number),
        )
        .send()
        .await
        .context("GitHub PR 상태 요청 실패")?
        .error_for_status()
        .context("GitHub PR 상태 조회 실패")?
        .json()
        .await
        .context("GitHub PR 상태 응답 해석 실패")
    }

    pub async fn fetch_diff(&self, pr: &PullRequest, total_files: usize) -> Result<ReviewDiff> {
        let files = self
            .request(
                Method::GET,
                &format!("/repos/{}/pulls/{}/files", pr.repo, pr.number),
            )
            .query(&[("per_page", MAX_FILES)])
            .send()
            .await
            .context("GitHub 변경 파일 요청 실패")?
            .error_for_status()
            .context("GitHub 변경 파일 조회 실패")?
            .json::<Vec<ChangedFile>>()
            .await
            .context("GitHub 변경 파일 응답 해석 실패")?;

        bounded_diff(files, total_files)
    }

    pub async fn post_comment(&self, pr: &PullRequest, body: &str) -> Result<()> {
        let response = self
            .request(
                Method::POST,
                &format!("/repos/{}/issues/{}/comments", pr.repo, pr.number),
            )
            .json(&serde_json::json!({ "body": body }))
            .send()
            .await
            .context("GitHub PR 댓글 요청 실패")?
            .error_for_status()
            .context("GitHub PR 댓글 등록 실패")?;
        ensure!(
            response.status() == StatusCode::CREATED,
            "GitHub PR 댓글 등록 실패 (HTTP {})",
            response.status()
        );
        Ok(())
    }
}

fn bounded_diff(files: Vec<ChangedFile>, total_files: usize) -> Result<ReviewDiff> {
    let total_files = total_files.max(files.len());
    let mut result = ReviewDiff {
        total_files,
        partial: false,
        files: Vec::new(),
    };
    let mut remaining = MAX_DIFF_BYTES;

    for file in files.into_iter().take(MAX_FILES) {
        let Some(patch) = file.patch.filter(|patch| !patch.trim().is_empty()) else {
            continue;
        };
        let clipped = truncate_patch(&patch);
        let file = ReviewFile {
            filename: file.filename,
            status: file.status,
            truncated: clipped.len() < patch.len(),
            patch: clipped.to_owned(),
        };

        // Charge the serialized size to account for escaped newlines and quotes.
        let size = serde_json::to_vec(&file)?.len() + 1;
        if size > remaining {
            continue;
        }
        remaining -= size;
        result.partial |= file.truncated;
        result.files.push(file);
    }
    result.partial |= result.files.len() < total_files;
    Ok(result)
}

fn truncate_patch(patch: &str) -> &str {
    if patch.len() <= MAX_PATCH_BYTES {
        return patch;
    }
    let mut end = MAX_PATCH_BYTES;
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &patch[..end];
    match prefix.rfind('\n') {
        Some(newline) if newline >= end / 2 => &prefix[..newline],
        _ => prefix,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_serialized_diff_and_marks_omissions() {
        let files = (0..45)
            .map(|index| ChangedFile {
                filename: format!("src/file-{index}.rs"),
                status: "modified".into(),
                patch: Some("+대장 \"quoted\"\n".repeat(600)),
            })
            .collect();
        let diff = bounded_diff(files, 45).unwrap();
        assert!(diff.partial);
        assert_eq!(diff.total_files, 45);
        assert!(!diff.files.is_empty());
        assert!(diff.files.len() < MAX_FILES);
        assert!(
            diff.files
                .iter()
                .all(|file| file.truncated && file.patch.len() <= MAX_PATCH_BYTES)
        );
        assert!(serde_json::to_vec(&diff.files).unwrap().len() <= MAX_DIFF_BYTES + 1);
    }
}
