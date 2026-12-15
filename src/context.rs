use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};

use crate::{
    github::{GitHubSession, PathFilter, PullRequest, ReviewDiff},
    repo_config::{CONFIG_PATH, RepoConfig},
};

const MAX_TREE_PATHS: usize = 300;
const MAX_CONTEXT_FILES: usize = 5;
const MAX_CONTEXT_FILE_BYTES: usize = 8_000;
const MAX_LINKED_ISSUES: usize = 3;
const MAX_ISSUE_BODY_BYTES: usize = 1_500;
const MAX_ANNOTATIONS: usize = 30;
const MAX_THREAD_COMMENTS: u32 = 100;
const CHECK_POLL: Duration = Duration::from_secs(15);
const RAW_ACCEPT: &str = "application/vnd.github.raw+json";

#[derive(Serialize)]
pub struct LinkedIssue {
    number: u64,
    title: String,
    body: String,
}

#[derive(Serialize)]
pub struct FileContent {
    filename: String,
    content: String,
    truncated: bool,
}

#[derive(Serialize)]
pub struct CheckNote {
    tool: String,
    path: String,
    line: u64,
    level: String,
    message: String,
}

#[derive(Default)]
pub struct RepoContext {
    pub issues: Vec<LinkedIssue>,
    pub files: Vec<String>,
    pub contents: Vec<FileContent>,
}

#[derive(Deserialize)]
pub struct ThreadAuthor {
    pub login: String,
}

#[derive(Deserialize)]
pub struct ThreadComment {
    pub id: u64,
    #[serde(default)]
    pub in_reply_to_id: Option<u64>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub diff_hunk: String,
    pub user: ThreadAuthor,
}

#[derive(Deserialize)]
struct CheckRuns {
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    id: u64,
    name: String,
    status: String,
    #[serde(default)]
    output: CheckOutput,
}

#[derive(Default, Deserialize)]
struct CheckOutput {
    #[serde(default)]
    annotations_count: u64,
}

#[derive(Deserialize)]
struct Annotation {
    path: String,
    start_line: u64,
    annotation_level: String,
    #[serde(default)]
    message: String,
}

impl GitHubSession<'_> {
    pub async fn repo_text(&self, repo: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
        let response = self
            .request_with_accept(
                Method::GET,
                &format!("/repos/{repo}/contents/{}", encode_path(path)),
                RAW_ACCEPT,
            )
            .query(&[("ref", git_ref)])
            .send()
            .await
            .context("GitHub 파일 요청 실패")?;
        if matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
        ) {
            return Ok(None);
        }

        let text = response
            .error_for_status()
            .context("GitHub 파일 조회 실패")?
            .text()
            .await
            .context("GitHub 파일 응답 해석 실패")?;
        Ok(Some(text))
    }

    pub async fn repo_config(&self, repo: &str, base_sha: &str) -> RepoConfig {
        if base_sha.is_empty() {
            return RepoConfig::default();
        }

        match self.repo_text(repo, CONFIG_PATH, base_sha).await {
            Ok(Some(text)) => RepoConfig::parse(&text).unwrap_or_else(|error| {
                tracing::warn!(repo, error = %format!("{error:#}"), "저장소 설정을 무시합니다");
                RepoConfig::default()
            }),
            Ok(None) => RepoConfig::default(),
            Err(error) => {
                tracing::warn!(repo, error = %format!("{error:#}"), "저장소 설정을 읽지 못했습니다");
                RepoConfig::default()
            }
        }
    }

    pub async fn repo_context(
        &self,
        pr: &PullRequest,
        pull_body: &str,
        diff: &ReviewDiff,
        is_ignored: PathFilter<'_>,
    ) -> RepoContext {
        let files = match self.tree_paths(&pr.repo, &pr.head_sha, is_ignored).await {
            Ok(files) => files,
            Err(error) => {
                tracing::warn!(repo = %pr.repo, error = %format!("{error:#}"), "파일 목록을 읽지 못했습니다");
                Vec::new()
            }
        };
        RepoContext {
            issues: self.linked_issues(&pr.repo, pull_body).await,
            files,
            contents: self.changed_contents(&pr.repo, &pr.head_sha, diff).await,
        }
    }

    pub async fn review_thread(
        &self,
        pr: &PullRequest,
        root_id: u64,
    ) -> Result<Vec<ThreadComment>> {
        let comments = self
            .request(
                Method::GET,
                &format!("/repos/{}/pulls/{}/comments", pr.repo, pr.number),
            )
            .query(&[("per_page", MAX_THREAD_COMMENTS)])
            .send()
            .await
            .context("GitHub 리뷰 댓글 요청 실패")?
            .error_for_status()
            .context("GitHub 리뷰 댓글 조회 실패")?
            .json::<Vec<ThreadComment>>()
            .await
            .context("GitHub 리뷰 댓글 응답 해석 실패")?;

        Ok(comments
            .into_iter()
            .filter(|comment| comment.id == root_id || comment.in_reply_to_id == Some(root_id))
            .collect())
    }

    pub async fn check_notes(
        &self,
        repo: &str,
        sha: &str,
        wait: Duration,
        diff: &ReviewDiff,
    ) -> Vec<CheckNote> {
        let deadline = tokio::time::Instant::now() + wait;
        let runs = loop {
            let runs = match self.check_runs(repo, sha).await {
                Ok(runs) => runs,
                Err(error) => {
                    tracing::warn!(repo, error = %format!("{error:#}"), "CI 검사 결과를 읽지 못했습니다");
                    return Vec::new();
                }
            };
            let waiting = runs.iter().any(|run| run.status != "completed");
            if !waiting || tokio::time::Instant::now() + CHECK_POLL > deadline {
                break runs;
            }
            tokio::time::sleep(CHECK_POLL).await;
        };

        let mut notes = Vec::new();
        for run in runs
            .iter()
            .filter(|run| run.status == "completed" && run.output.annotations_count > 0)
        {
            if notes.len() >= MAX_ANNOTATIONS {
                break;
            }
            let annotations = match self.annotations(repo, run.id).await {
                Ok(annotations) => annotations,
                Err(error) => {
                    tracing::warn!(repo, error = %format!("{error:#}"), "검사 주석을 읽지 못했습니다");
                    continue;
                }
            };
            for annotation in annotations {
                let in_diff = diff
                    .files
                    .iter()
                    .any(|file| file.filename == annotation.path);
                if !in_diff || annotation.annotation_level == "notice" {
                    continue;
                }
                if notes.len() >= MAX_ANNOTATIONS {
                    break;
                }
                notes.push(CheckNote {
                    tool: clip(&run.name, 80),
                    path: annotation.path,
                    line: annotation.start_line,
                    level: annotation.annotation_level,
                    message: clip(&annotation.message, 400),
                });
            }
        }
        notes
    }

    async fn tree_paths(
        &self,
        repo: &str,
        sha: &str,
        is_ignored: PathFilter<'_>,
    ) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Tree {
            tree: Vec<Entry>,
        }

        #[derive(Deserialize)]
        struct Entry {
            path: String,
            #[serde(rename = "type")]
            kind: String,
        }

        let tree: Tree = self
            .request(Method::GET, &format!("/repos/{repo}/git/trees/{sha}"))
            .query(&[("recursive", "1")])
            .send()
            .await
            .context("GitHub 파일 목록 요청 실패")?
            .error_for_status()
            .context("GitHub 파일 목록 조회 실패")?
            .json()
            .await
            .context("GitHub 파일 목록 응답 해석 실패")?;

        let mut paths = tree
            .tree
            .into_iter()
            .filter(|entry| entry.kind == "blob" && !is_ignored(&entry.path))
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        paths.sort_by_key(|path| (path.matches('/').count(), path.clone()));
        paths.truncate(MAX_TREE_PATHS);
        Ok(paths)
    }

    async fn linked_issues(&self, repo: &str, pull_body: &str) -> Vec<LinkedIssue> {
        #[derive(Deserialize)]
        struct Issue {
            title: String,
            body: Option<String>,
        }

        let mut issues = Vec::new();
        for number in linked_issue_numbers(pull_body)
            .into_iter()
            .take(MAX_LINKED_ISSUES)
        {
            let response = self
                .request(Method::GET, &format!("/repos/{repo}/issues/{number}"))
                .send()
                .await;
            let Ok(response) = response else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            let Ok(issue) = response.json::<Issue>().await else {
                continue;
            };
            issues.push(LinkedIssue {
                number,
                title: clip(&issue.title, 200),
                body: clip(&issue.body.unwrap_or_default(), MAX_ISSUE_BODY_BYTES),
            });
        }
        issues
    }

    async fn changed_contents(
        &self,
        repo: &str,
        head_sha: &str,
        diff: &ReviewDiff,
    ) -> Vec<FileContent> {
        let mut contents = Vec::new();
        for file in diff
            .files
            .iter()
            .filter(|file| file.status != "removed")
            .take(MAX_CONTEXT_FILES)
        {
            match self.repo_text(repo, &file.filename, head_sha).await {
                Ok(Some(text)) => contents.push(FileContent {
                    filename: file.filename.clone(),
                    truncated: text.len() > MAX_CONTEXT_FILE_BYTES,
                    content: clip(&text, MAX_CONTEXT_FILE_BYTES),
                }),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(repo, error = %format!("{error:#}"), "파일 내용을 읽지 못했습니다");
                }
            }
        }
        contents
    }

    async fn check_runs(&self, repo: &str, sha: &str) -> Result<Vec<CheckRun>> {
        let runs: CheckRuns = self
            .request(
                Method::GET,
                &format!("/repos/{repo}/commits/{sha}/check-runs"),
            )
            .query(&[("per_page", 30)])
            .send()
            .await
            .context("GitHub 검사 목록 요청 실패")?
            .error_for_status()
            .context("GitHub 검사 목록 조회 실패")?
            .json()
            .await
            .context("GitHub 검사 목록 응답 해석 실패")?;
        Ok(runs.check_runs)
    }

    async fn annotations(&self, repo: &str, run_id: u64) -> Result<Vec<Annotation>> {
        self.request(
            Method::GET,
            &format!("/repos/{repo}/check-runs/{run_id}/annotations"),
        )
        .query(&[("per_page", MAX_ANNOTATIONS)])
        .send()
        .await
        .context("GitHub 검사 주석 요청 실패")?
        .error_for_status()
        .context("GitHub 검사 주석 조회 실패")?
        .json()
        .await
        .context("GitHub 검사 주석 응답 해석 실패")
    }
}

pub fn clip(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

fn encode_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn linked_issue_numbers(body: &str) -> Vec<u64> {
    const KEYWORDS: [&str; 9] = [
        "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
    ];

    let words = body.split_whitespace().collect::<Vec<_>>();
    let mut numbers = Vec::new();
    for pair in words.windows(2) {
        let keyword = pair[0].trim_end_matches(':').to_ascii_lowercase();
        if !KEYWORDS.contains(&keyword.as_str()) {
            continue;
        }
        let Some(digits) = pair[1].strip_prefix('#') else {
            continue;
        };
        let digits = digits.trim_end_matches(|character: char| !character.is_ascii_digit());
        let Ok(number) = digits.parse::<u64>() else {
            continue;
        };
        if number > 0 && !numbers.contains(&number) {
            numbers.push(number);
        }
    }
    numbers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_closing_keywords_and_ignores_plain_references() {
        let body = "Fixes #12, see #99.\nresolves: #7\nCloses #12 and relates to #5";
        assert_eq!(linked_issue_numbers(body), [12, 7]);
        assert!(linked_issue_numbers("nothing here").is_empty());
    }

    #[test]
    fn encodes_unsafe_path_bytes_only() {
        assert_eq!(encode_path("src/a b#.rs"), "src/a%20b%23.rs");
        assert_eq!(encode_path("한.rs"), "%ED%95%9C.rs");
    }

    #[test]
    fn clip_respects_utf8_boundaries() {
        assert_eq!(clip("대장대장", 7), "대장");
        assert_eq!(clip("abc", 10), "abc");
    }
}
