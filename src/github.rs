use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method, RequestBuilder, StatusCode, header, header::HeaderValue};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use crate::github_app::{GitHubApp, Installation};

const MAX_FILES: usize = 40;
const MAX_PATCH_BYTES: usize = 4_000;
const MAX_DIFF_BYTES: usize = 24_000;
const DEFAULT_ACCEPT: &str = "application/vnd.github+json";

pub type PathFilter<'a> = &'a (dyn Fn(&str) -> bool + Sync);

#[derive(Clone)]
pub struct GitHub {
    http: Client,
    auth: GitHubAuth,
    base_url: String,
    bot_login: Arc<OnceCell<String>>,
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
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub base: Base,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Default, Deserialize)]
pub struct Base {
    #[serde(default)]
    pub sha: String,
}

impl PullStatus {
    pub fn open_head_sha(&self) -> Option<&str> {
        (self.state == "open").then_some(self.head.sha.as_str())
    }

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
    pub status: String,
    patch: String,
    truncated: bool,
    #[serde(skip)]
    valid_lines: BTreeMap<u64, usize>,
}

impl ReviewFile {
    pub fn contains_range(&self, start: u64, end: u64) -> bool {
        let Some(hunk) = self.valid_lines.get(&start) else {
            return false;
        };
        (start..=end).all(|line| self.valid_lines.get(&line) == Some(hunk))
    }
}

#[derive(Clone, Serialize)]
pub struct InlineComment {
    pub path: String,
    pub line: u64,
    pub side: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_side: Option<&'static str>,
    pub body: String,
}

impl GitHub {
    pub fn new(http: Client, auth: GitHubAuth, base_url: &str) -> Self {
        Self {
            http,
            auth,
            base_url: base_url.to_owned(),
            bot_login: Arc::new(OnceCell::new()),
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

    pub async fn bot_login(&self) -> Result<String> {
        self.bot_login
            .get_or_try_init(|| async {
                match &self.auth {
                    GitHubAuth::App(app) => {
                        let slug = app.slug(&self.http, &self.base_url).await?;
                        Ok::<String, anyhow::Error>(format!("{slug}[bot]"))
                    }
                    GitHubAuth::Pat(token) => {
                        #[derive(Deserialize)]
                        struct User {
                            login: String,
                        }

                        let user: User = self
                            .http
                            .get(format!("{}/user", self.base_url))
                            .header(header::AUTHORIZATION, token.clone())
                            .header(header::ACCEPT, DEFAULT_ACCEPT)
                            .header("x-github-api-version", "2022-11-28")
                            .send()
                            .await
                            .context("GitHub 사용자 요청 실패")?
                            .error_for_status()
                            .context("GitHub 사용자 조회 실패")?
                            .json()
                            .await
                            .context("GitHub 사용자 응답 해석 실패")?;
                        Ok::<String, anyhow::Error>(user.login)
                    }
                }
            })
            .await
            .cloned()
    }
}

impl GitHubSession<'_> {
    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.request_with_accept(method, path, DEFAULT_ACCEPT)
    }

    pub(crate) fn request_with_accept(
        &self,
        method: Method,
        path: &str,
        accept: &str,
    ) -> RequestBuilder {
        self.github
            .http
            .request(method, format!("{}{path}", self.github.base_url))
            .header(header::AUTHORIZATION, self.token.clone())
            .header(header::ACCEPT, accept)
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

    pub async fn fetch_diff(
        &self,
        pr: &PullRequest,
        total_files: usize,
        is_ignored: PathFilter<'_>,
    ) -> Result<ReviewDiff> {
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

        bounded_diff(files, total_files, is_ignored)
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

    pub async fn post_review(
        &self,
        pr: &PullRequest,
        body: &str,
        comments: &[InlineComment],
    ) -> Result<bool> {
        let response = self
            .request(
                Method::POST,
                &format!("/repos/{}/pulls/{}/reviews", pr.repo, pr.number),
            )
            .json(&serde_json::json!({
                "commit_id": pr.head_sha,
                "body": body,
                "event": "COMMENT",
                "comments": comments,
            }))
            .send()
            .await
            .context("GitHub PR 리뷰 요청 실패")?;
        if response.status() == StatusCode::UNPROCESSABLE_ENTITY && !comments.is_empty() {
            return Ok(false);
        }
        ensure!(
            response.status() == StatusCode::OK,
            "GitHub PR 리뷰 등록 실패 (HTTP {})",
            response.status()
        );
        Ok(true)
    }

    pub async fn reply_to_review_comment(
        &self,
        pr: &PullRequest,
        comment_id: u64,
        body: &str,
    ) -> Result<()> {
        let response = self
            .request(
                Method::POST,
                &format!(
                    "/repos/{}/pulls/{}/comments/{comment_id}/replies",
                    pr.repo, pr.number
                ),
            )
            .json(&serde_json::json!({ "body": body }))
            .send()
            .await
            .context("GitHub 리뷰 답글 요청 실패")?
            .error_for_status()
            .context("GitHub 리뷰 답글 등록 실패")?;
        ensure!(
            response.status() == StatusCode::CREATED,
            "GitHub 리뷰 답글 등록 실패 (HTTP {})",
            response.status()
        );
        Ok(())
    }
}

fn bounded_diff(
    files: Vec<ChangedFile>,
    total_files: usize,
    is_ignored: &dyn Fn(&str) -> bool,
) -> Result<ReviewDiff> {
    let ignored = files
        .iter()
        .filter(|file| is_ignored(&file.filename))
        .count();
    let total_files = total_files.max(files.len()).saturating_sub(ignored);
    let mut result = ReviewDiff {
        total_files,
        partial: false,
        files: Vec::new(),
    };
    let mut remaining = MAX_DIFF_BYTES;

    for file in files.into_iter().take(MAX_FILES) {
        if is_ignored(&file.filename) {
            continue;
        }
        let Some(patch) = file.patch.filter(|patch| !patch.trim().is_empty()) else {
            continue;
        };
        let clipped = truncate_patch(&patch);
        let (numbered, valid_lines) = annotate_patch(clipped);
        let file = ReviewFile {
            filename: file.filename,
            status: file.status,
            truncated: clipped.len() < patch.len(),
            patch: numbered,
            valid_lines,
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

fn annotate_patch(patch: &str) -> (String, BTreeMap<u64, usize>) {
    let mut valid_lines = BTreeMap::new();
    let mut numbered = String::with_capacity(patch.len() + patch.len() / 8);
    let mut next_line: Option<u64> = None;
    let mut hunk = 0;

    for line in patch.lines() {
        if line.starts_with("@@") {
            hunk += 1;
            next_line = hunk_start(line);
            numbered.push_str(line);
        } else if let Some(number) = next_line {
            if matches!(line.as_bytes().first(), Some(b'-' | b'\\')) {
                numbered.push_str("      ");
                numbered.push_str(line);
            } else {
                valid_lines.insert(number, hunk);
                numbered.push_str(&format!("{number:>5} {line}"));
                next_line = Some(number + 1);
            }
        } else {
            numbered.push_str(line);
        }
        numbered.push('\n');
    }
    numbered.pop();
    (numbered, valid_lines)
}

fn hunk_start(header: &str) -> Option<u64> {
    let added = header
        .split_whitespace()
        .find(|part| part.starts_with('+'))?;
    added[1..].split(',').next()?.parse().ok()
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
        let diff = bounded_diff(files, 45, &|_| false).unwrap();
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

    #[test]
    fn ignored_files_are_skipped_and_not_counted_as_omitted() {
        let files = ["src/a.rs", "Cargo.lock"]
            .into_iter()
            .map(|name| ChangedFile {
                filename: name.into(),
                status: "modified".into(),
                patch: Some("+x".into()),
            })
            .collect();
        let diff = bounded_diff(files, 2, &|path| path == "Cargo.lock").unwrap();
        assert_eq!(diff.total_files, 1);
        assert_eq!(diff.files.len(), 1);
        assert!(!diff.partial);
    }

    #[test]
    fn numbers_new_side_lines_and_tracks_hunks() {
        let patch = "@@ -1,3 +1,4 @@\n keep\n-old\n+new\n+newer\n tail\n@@ -20 +21,2 @@\n+z\n y";
        let (numbered, valid) = annotate_patch(patch);
        let expected = [
            "@@ -1,3 +1,4 @@",
            "    1  keep",
            "      -old",
            "    2 +new",
            "    3 +newer",
            "    4  tail",
            "@@ -20 +21,2 @@",
            "   21 +z",
            "   22  y",
        ]
        .join("\n");
        assert_eq!(numbered, expected);
        assert_eq!(valid.get(&2), Some(&1));
        assert_eq!(valid.get(&21), Some(&2));
        assert_eq!(valid.get(&5), None);

        let file = ReviewFile {
            filename: "a.rs".into(),
            status: "modified".into(),
            patch: numbered,
            truncated: false,
            valid_lines: valid,
        };
        assert!(file.contains_range(2, 4));
        assert!(!file.contains_range(4, 21));
        assert!(!file.contains_range(5, 5));
    }

    #[test]
    fn patch_without_hunk_header_is_left_unchanged() {
        let (numbered, valid) = annotate_patch("+example()");
        assert_eq!(numbered, "+example()");
        assert!(valid.is_empty());
    }
}
