use std::time::Duration;

use axum::{
    Json,
    body::Body,
    http::Request,
    routing::{get, post},
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use reqwest::{Client, header::HeaderValue};
use rsa::{
    RsaPrivateKey,
    pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey},
    rand_core::OsRng,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tower::ServiceExt;

use super::*;
use crate::{
    github::{GitHub, GitHubAuth},
    github_app::GitHubApp,
    review::Llm,
    state::{AccessMode, Store},
};

const SECRET: &str = "It's a Secret to Everybody";
const SIGNATURE: &str = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn accepts_githubs_documented_signature() {
    assert!(verify_signature(
        SECRET.as_bytes(),
        b"Hello, World!",
        SIGNATURE
    ));
}

#[test]
fn rejects_changed_body_wrong_secret_and_malformed_signature() {
    assert!(!verify_signature(
        SECRET.as_bytes(),
        b"Hello, World!\n",
        SIGNATURE
    ));
    assert!(!verify_signature(
        b"wrong secret",
        b"Hello, World!",
        SIGNATURE
    ));
    for signature in ["", "sha1=00", "sha256=00", "sha256=zz"] {
        assert!(!verify_signature(
            SECRET.as_bytes(),
            b"Hello, World!",
            signature
        ));
    }
}

#[tokio::test]
async fn rejects_unsigned_requests_and_ignores_unhandled_events() {
    let router = router(test_state(
        "http://127.0.0.1:9",
        GitHubAuth::Pat(HeaderValue::from_static("Bearer test-github")),
    ));
    let unsigned = Request::post("/webhook")
        .header("x-github-event", "pull_request")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(
        router.clone().oneshot(unsigned).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    for (event, payload, expected) in [
        ("ping", json!({}), StatusCode::OK),
        (
            "pull_request",
            json!({ "action": "closed" }),
            StatusCode::OK,
        ),
        (
            "pull_request",
            json!({ "action": "opened" }),
            StatusCode::BAD_REQUEST,
        ),
        (
            "pull_request",
            json!({
                "action": "opened", "number": 7,
                "repository": { "full_name": "owner/../escape" },
                "pull_request": { "head": { "sha": SHA } }
            }),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let response = router
            .clone()
            .oneshot(signed(event, &payload))
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
}

const PATCH: &str = "@@ -1 +1,2 @@\n context\n+example()";

#[tokio::test]
async fn acknowledges_before_review_posts_inline_comments_and_deduplicates_the_head() {
    let (app, public_key) = test_app();
    let (posted, mut reviews) = mpsc::unbounded_channel();
    let release_review = Arc::new(Notify::new());
    let upstream = token_route(Router::new(), public_key)
        .route("/app", get(|| async { Json(json!({ "slug": "codesamsamsami" })) }))
        .route("/repos/owner/repo/pulls/7", get(|headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer test-installation-token");
            Json(json!({
                "state": "open", "head": { "sha": SHA }, "changed_files": 2,
                "title": "테스트 PR", "body": "Fixes #3", "base": { "sha": SHA }
            }))
        }))
        .route("/repos/owner/repo/pulls/7/files", get(|| async {
            Json(json!([
                { "filename": "src/main.rs", "status": "modified", "patch": PATCH },
                { "filename": "logo.png", "status": "added" }
            ]))
        }))
        .route("/repos/owner/repo/contents/{*path}", get(|| async {
            Json(json!({ "instructions": "저장소 규칙 확인", "ignore_paths": ["docs/**"], "diagram": false }))
        }))
        .route("/repos/owner/repo/issues/3", get(|| async {
            Json(json!({ "title": "버그", "body": "재현 방법" }))
        }))
        .route("/repos/owner/repo/git/trees/{sha}", get(|| async {
            Json(json!({ "tree": [{ "path": "src/main.rs", "type": "blob" }, { "path": "src", "type": "tree" }] }))
        }))
        .route("/v1/responses", post({
            let release_review = release_review.clone();
            move |headers: HeaderMap, Json(request): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer test-llm");
                assert_eq!(request["store"], false);
                assert_eq!(request["text"]["format"]["strict"], true);
                if request["text"]["format"]["name"] == "review_comment_repair" {
                    let input: Value = serde_json::from_str(request["input"][0]["content"].as_str().unwrap()).unwrap();
                    assert_eq!(input["findings_to_rewrite"][0]["line"], 2);
                    return Json(json!({
                        "status": "completed",
                        "output": [{ "type": "message", "content": [{
                            "type": "output_text",
                            "text": json!({"comments": [{"index": 0, "comment": "빈 입력을 넘기면 TypeError가 발생합니다."}]}).to_string()
                        }]}]
                    }));
                }
                let instructions = request["instructions"].as_str().unwrap();
                assert!(instructions.contains("대장"));
                assert!(instructions.contains("저장소 규칙 확인"));
                assert!(instructions.contains("Always set diagram to an empty string"));
                let input: Value = serde_json::from_str(request["input"][0]["content"].as_str().unwrap()).unwrap();
                assert_eq!(input["pull_request"]["title"], "테스트 PR");
                assert_eq!(input["linked_issues"][0]["number"], 3);
                assert_eq!(input["repository_files"], json!(["src/main.rs"]));
                assert_eq!(input["changed_files_full_content"][0]["filename"], "src/main.rs");
                assert_eq!(input["diff"]["files"].as_array().unwrap().len(), 1);
                assert!(input["diff"]["files"][0]["patch"].as_str().unwrap().contains("2 +example()"));
                release_review.notified().await;
                Json(json!({
                    "status": "completed",
                    "output": [
                        { "type": "reasoning" },
                        { "type": "message", "content": [{
                            "type": "output_text",
                            "text": json!({
                                "summary": "대장, 한 가지 확인해요!",
                                "diagram": "",
                                "findings": [
                                    { "filename": "src/main.rs", "line": 2, "start_line": null, "comment": "빈 입력일 때 \u{0060}", "suggestion": "example2()" },
                                    { "filename": "src/main.rs", "line": null, "start_line": null, "comment": "전반적으로 확인해 주세요.", "suggestion": null },
                                    { "filename": "unseen.rs", "line": 1, "start_line": null, "comment": "제공되지 않은 파일", "suggestion": null }
                                ]
                            }).to_string()
                        }]}
                    ]
                }))
            }
        }))
        .route("/repos/owner/repo/pulls/7/reviews", post(
            move |headers: HeaderMap, Json(review): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer test-installation-token");
                posted.send(review).unwrap();
                StatusCode::OK
            },
        ));

    let (upstream_task, address) = serve(upstream).await;
    let router = router(test_state(
        &format!("http://{address}"),
        GitHubAuth::App(app),
    ));

    let mut payload = json!({
        "action": "opened", "number": 7,
        "repository": { "full_name": "Owner/Repo", "id": 456 },
        "installation": { "id": 123 },
        "pull_request": { "head": { "sha": SHA } }
    });
    let accepted = tokio::time::timeout(
        Duration::from_secs(2),
        router.clone().oneshot(signed("pull_request", &payload)),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);

    payload["action"] = json!("synchronize");
    let duplicate = router
        .clone()
        .oneshot(signed("pull_request", &payload))
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::OK);
    release_review.notify_one();

    let review = tokio::time::timeout(Duration::from_secs(5), reviews.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(review["event"], "COMMENT");
    assert_eq!(review["commit_id"], SHA);
    let comment = &review["comments"][0];
    assert_eq!(review["comments"].as_array().unwrap().len(), 1);
    assert_eq!(comment["path"], "src/main.rs");
    assert_eq!(comment["line"], 2);
    assert_eq!(comment["side"], "RIGHT");
    assert!(comment.get("start_line").is_none());
    assert!(
        comment["body"]
            .as_str()
            .unwrap()
            .contains("```suggestion\nexample2()\n```")
    );

    assert!(
        review["comments"][0]["body"]
            .as_str()
            .unwrap()
            .contains("TypeError가 발생합니다")
    );
    let body = review["body"].as_str().unwrap();
    assert!(body.contains("대장"));
    assert!(body.contains("src/main\\.rs"));
    assert!(body.contains("전체 2개 파일 중 1개"));
    assert!(!body.contains("unseen"));
    assert!(!body.contains("mermaid"));

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        router
            .clone()
            .oneshot(signed("pull_request", &payload))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let command = json!({
        "action": "created",
        "repository": { "full_name": "Owner/Repo", "id": 456 },
        "installation": { "id": 123 },
        "sender": { "type": "User" },
        "issue": { "number": 7, "pull_request": {} },
        "comment": {
            "id": 99, "body": "@codesamsamsami 리뷰해줘",
            "author_association": "MEMBER", "user": { "login": "maintainer" }
        }
    });
    let accepted = router
        .clone()
        .oneshot(signed("issue_comment", &command))
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);

    let duplicate = router
        .oneshot(signed("issue_comment", &command))
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::OK);
    release_review.notify_one();
    let rerun = tokio::time::timeout(Duration::from_secs(5), reviews.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rerun["commit_id"], SHA);
    assert!(!rerun["comments"].as_array().unwrap().is_empty());

    upstream_task.abort();
}

#[tokio::test]
async fn falls_back_to_a_plain_review_when_github_rejects_inline_comments() {
    let (app, public_key) = test_app();
    let (posted, mut reviews) = mpsc::unbounded_channel();
    let upstream = token_route(Router::new(), public_key)
        .route("/repos/owner/repo/pulls/7", get(|| async {
            Json(json!({ "state": "open", "head": { "sha": SHA }, "changed_files": 1 }))
        }))
        .route("/repos/owner/repo/pulls/7/files", get(|| async {
            Json(json!([{ "filename": "src/main.rs", "status": "modified", "patch": PATCH }]))
        }))
        .route("/v1/responses", post(|| async {
            Json(json!({
                "status": "completed",
                "output": [{ "type": "message", "content": [{
                    "type": "output_text",
                    "text": json!({
                        "summary": "요약",
                        "diagram": "",
                        "findings": [{ "filename": "src/main.rs", "line": 2, "start_line": null, "comment": "확인", "suggestion": null }]
                    }).to_string()
                }]}]
            }))
        }))
        .route("/repos/owner/repo/pulls/7/reviews", post(
            move |Json(review): Json<Value>| async move {
                let has_inline = !review["comments"].as_array().unwrap().is_empty();
                posted.send(review).unwrap();
                if has_inline { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK }
            },
        ));

    let (upstream_task, address) = serve(upstream).await;
    let router = router(test_state(
        &format!("http://{address}"),
        GitHubAuth::App(app),
    ));
    let payload = json!({
        "action": "opened", "number": 7,
        "repository": { "full_name": "owner/repo", "id": 456 },
        "installation": { "id": 123 },
        "pull_request": { "head": { "sha": SHA } }
    });
    assert_eq!(
        router
            .oneshot(signed("pull_request", &payload))
            .await
            .unwrap()
            .status(),
        StatusCode::ACCEPTED
    );

    let first = tokio::time::timeout(Duration::from_secs(5), reviews.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first["comments"].as_array().unwrap().len(), 1);
    let second = tokio::time::timeout(Duration::from_secs(5), reviews.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(second["comments"].as_array().unwrap().is_empty());
    assert!(second["body"].as_str().unwrap().contains("src/main\\.rs:2"));

    upstream_task.abort();
}

#[tokio::test]
async fn replies_in_a_bot_thread_and_remembers_maintainer_preferences() {
    let (app, public_key) = test_app();
    let store = Store::in_memory(AccessMode::Open);
    let (posted, mut replies) = mpsc::unbounded_channel();
    let upstream = token_route(Router::new(), public_key)
        .route("/app", get(|| async { Json(json!({ "slug": "reviewer-bot" })) }))
        .route("/repos/owner/repo/pulls/7", get(|| async {
            Json(json!({ "state": "open", "head": { "sha": SHA }, "changed_files": 1, "title": "제목" }))
        }))
        .route("/repos/owner/repo/pulls/7/comments", get(|| async {
            Json(json!([
                { "id": 50, "body": "버그 같아요", "path": "src/main.rs", "diff_hunk": "@@ -1 +1 @@", "user": { "login": "reviewer-bot[bot]" } },
                { "id": 55, "in_reply_to_id": 50, "body": "의도한 거야. 앞으로 지적하지 마", "user": { "login": "maintainer" } },
                { "id": 60, "body": "다른 스레드", "user": { "login": "someone" } }
            ]))
        }))
        .route("/v1/responses", post(|Json(request): Json<Value>| async move {
            let input: Value = serde_json::from_str(request["input"][0]["content"].as_str().unwrap()).unwrap();
            assert_eq!(input["file"], "src/main.rs");
            assert_eq!(input["conversation"].as_array().unwrap().len(), 2);
            Json(json!({
                "status": "completed",
                "output": [{ "type": "message", "content": [{
                    "type": "output_text",
                    "text": json!({ "reply": "알겠어요 @octocat", "learning": "의도한 패턴은 지적하지 않는다" }).to_string()
                }]}]
            }))
        }))
        .route("/repos/owner/repo/pulls/7/comments/50/replies", post(
            move |Json(reply): Json<Value>| async move {
                posted.send(reply).unwrap();
                StatusCode::CREATED
            },
        ));

    let (upstream_task, address) = serve(upstream).await;
    let router = router(test_state_with(
        &format!("http://{address}"),
        GitHubAuth::App(app),
        store.clone(),
    ));
    let mut payload = json!({
        "action": "created",
        "repository": { "full_name": "owner/repo", "id": 456 },
        "installation": { "id": 123 },
        "sender": { "type": "User" },
        "pull_request": { "number": 7 },
        "comment": {
            "id": 55, "in_reply_to_id": 50, "body": "의도한 거야. 앞으로 지적하지 마",
            "author_association": "OWNER", "user": { "login": "maintainer" }
        }
    });

    payload["comment"]["author_association"] = json!("NONE");
    let ignored = router
        .clone()
        .oneshot(signed("pull_request_review_comment", &payload))
        .await
        .unwrap();
    assert_eq!(ignored.status(), StatusCode::OK);

    payload["comment"]["author_association"] = json!("OWNER");
    let accepted = router
        .oneshot(signed("pull_request_review_comment", &payload))
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);

    let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv())
        .await
        .unwrap()
        .unwrap();
    let body = reply["body"].as_str().unwrap();
    assert!(body.contains("알겠어요"));
    assert!(!body.contains("@octocat"));
    assert!(body.contains("기억해 둘게요"));
    assert_eq!(
        store.learnings("owner/repo"),
        ["의도한 패턴은 지적하지 않는다"]
    );

    upstream_task.abort();
}

#[tokio::test]
async fn unapproved_owner_waits_until_the_operator_approves() {
    let store = Store::in_memory(AccessMode::Approval);
    let http = Client::builder().no_proxy().build().unwrap();
    let github = GitHub::new(
        http.clone(),
        GitHubAuth::Pat(HeaderValue::from_static("Bearer test-github")),
        "http://127.0.0.1:9",
    );
    let llm = Llm::new(
        http,
        HeaderValue::from_static("Bearer test-llm"),
        "test-model".into(),
        "대장처럼".into(),
        "http://127.0.0.1:9",
    );
    let state = WebhookState::new(SECRET.into(), Reviewer::new(github, llm, store.clone()))
        .with_admin_token(Some("admin-token-0123456789".into()));
    let router = router(state);
    let payload = json!({
        "action": "opened", "number": 7,
        "repository": { "full_name": "Newcomer/Repo" },
        "pull_request": { "head": { "sha": SHA } }
    });

    let waiting = router
        .clone()
        .oneshot(signed("pull_request", &payload))
        .await
        .unwrap();
    assert_eq!(waiting.status(), StatusCode::OK);
    assert_eq!(store.snapshot()["pending"][0]["owner"], "newcomer");

    let anonymous = Request::get("/admin/requests").body(Body::empty()).unwrap();
    assert_eq!(
        router.clone().oneshot(anonymous).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let wrong = Request::post("/admin/approve/newcomer")
        .header("authorization", "Bearer wrong-token-0123456789")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(wrong).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let listing = Request::get("/admin/requests")
        .header("authorization", "Bearer admin-token-0123456789")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(listing).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let listed: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(listed["pending"][0]["owner"], "newcomer");

    let approve = Request::post("/admin/approve/newcomer")
        .header("authorization", "Bearer admin-token-0123456789")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(approve).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(store.check("newcomer", "newcomer/repo"), Access::Allowed);

    let unknown = Request::post("/admin/promote/newcomer")
        .header("authorization", "Bearer admin-token-0123456789")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(unknown).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}

fn test_app() -> (GitHubApp, String) {
    let key = RsaPrivateKey::new(&mut OsRng, 2048).unwrap();
    let app = GitHubApp::new(
        "test-client-id".into(),
        key.to_pkcs1_pem(Default::default()).unwrap().as_bytes(),
    )
    .unwrap();
    let public_key = key
        .to_public_key()
        .to_pkcs1_pem(Default::default())
        .unwrap();
    (app, public_key)
}

fn token_route(router: Router, public_key: String) -> Router {
    router.route(
        "/app/installations/123/access_tokens",
        post(
            move |headers: HeaderMap, Json(request): Json<Value>| async move {
                let authorization = headers["authorization"].to_str().unwrap();
                let key = DecodingKey::from_rsa_pem(public_key.as_bytes()).unwrap();
                let mut validation = Validation::new(Algorithm::RS256);
                validation.set_issuer(&["test-client-id"]);
                let claims = decode::<Value>(
                    authorization.strip_prefix("Bearer ").unwrap(),
                    &key,
                    &validation,
                )
                .unwrap()
                .claims;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs();
                assert!(claims["iat"].as_u64().unwrap() <= now);
                assert!(claims["exp"].as_u64().unwrap() <= now + 600);
                assert_eq!(
                    request,
                    json!({ "repository_ids": [456], "permissions": { "pull_requests": "write" } })
                );
                (
                    StatusCode::CREATED,
                    Json(json!({ "token": "test-installation-token" })),
                )
            },
        ),
    )
}

async fn serve(upstream: Router) -> (tokio::task::JoinHandle<()>, std::net::SocketAddr) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    (task, address)
}

fn test_state(url: &str, auth: GitHubAuth) -> WebhookState {
    test_state_with(url, auth, Store::in_memory(AccessMode::Open))
}

fn test_state_with(url: &str, auth: GitHubAuth, store: Store) -> WebhookState {
    let http = Client::builder().no_proxy().build().unwrap();
    let github = GitHub::new(http.clone(), auth, url);
    let llm = Llm::new(
        http,
        HeaderValue::from_static("Bearer test-llm"),
        "test-model".into(),
        "대장처럼".into(),
        url,
    );
    WebhookState::new(SECRET.into(), Reviewer::new(github, llm, store))
}

fn signed(event: &str, body: &Value) -> Request<Body> {
    let body = serde_json::to_vec(body).unwrap();
    let mut mac = HmacSha256::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(&body);
    Request::post("/webhook")
        .header("x-github-event", event)
        .header(
            "x-hub-signature-256",
            format!("sha256={}", hex::encode(mac.finalize().into_bytes())),
        )
        .body(Body::from(body))
        .unwrap()
}
