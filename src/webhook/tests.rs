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
    review::OpenAi,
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

#[tokio::test]
async fn acknowledges_before_review_posts_one_comment_and_deduplicates_the_head() {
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
    let (posted, mut comments) = mpsc::unbounded_channel();
    let release_review = Arc::new(Notify::new());
    let upstream = Router::new()
        .route("/app/installations/123/access_tokens", post(
            move |headers: HeaderMap, Json(request): Json<Value>| async move {
                let authorization = headers["authorization"].to_str().unwrap();
                let key = DecodingKey::from_rsa_pem(public_key.as_bytes()).unwrap();
                let mut validation = Validation::new(Algorithm::RS256);
                validation.set_issuer(&["test-client-id"]);
                let claims = decode::<Value>(authorization.strip_prefix("Bearer ").unwrap(), &key, &validation).unwrap().claims;
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
                assert!(claims["iat"].as_u64().unwrap() <= now);
                assert!(claims["exp"].as_u64().unwrap() <= now + 600);
                assert_eq!(request, json!({ "repository_ids": [456], "permissions": { "pull_requests": "write" } }));
                (StatusCode::CREATED, Json(json!({ "token": "test-installation-token" })))
            }
        ))
        .route("/repos/owner/repo/pulls/7", get(|headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer test-installation-token");
            Json(json!({ "state": "open", "head": { "sha": SHA }, "changed_files": 2 }))
        }))
        .route("/repos/owner/repo/pulls/7/files", get(|| async {
            Json(json!([
                { "filename": "src/main.rs", "status": "modified", "patch": "+example()" },
                { "filename": "logo.png", "status": "added" }
            ]))
        }))
        .route("/v1/responses", post({
            let release_review = release_review.clone();
            move |headers: HeaderMap, Json(request): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer test-openai");
                assert_eq!(request["store"], false);
                assert_eq!(request["text"]["format"]["strict"], true);
                assert!(request["instructions"].as_str().unwrap().contains("대장"));
                let diff: Value = serde_json::from_str(request["input"][0]["content"].as_str().unwrap()).unwrap();
                assert_eq!(diff["files"][0]["patch"], "+example()");
                assert_eq!(diff["files"].as_array().unwrap().len(), 1);
                release_review.notified().await;
                Json(json!({
                    "status": "completed",
                    "output": [
                        { "type": "reasoning" },
                        { "type": "message", "content": [{
                            "type": "output_text",
                            "text": json!({
                                "summary": "대장, 한 가지 확인해요!",
                                "findings": [
                                    { "filename": "src/main.rs", "comment": "오류를 확인해 주세요." },
                                    { "filename": "unseen.rs", "comment": "제공되지 않은 파일" }
                                ]
                            }).to_string()
                        }]}
                    ]
                }))
            }
        }))
        .route("/repos/owner/repo/issues/7/comments", post(
            move |headers: HeaderMap, Json(comment): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer test-installation-token");
                posted.send(comment).unwrap();
                StatusCode::CREATED
            },
        ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let router = router(test_state(&format!("http://{addr}"), GitHubAuth::App(app)));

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

    let posted = tokio::time::timeout(Duration::from_secs(5), comments.recv())
        .await
        .unwrap()
        .unwrap();
    let body = posted["body"].as_str().unwrap();
    assert!(body.contains("대장"));
    assert!(body.contains("src/main\\.rs"));
    assert!(body.contains("전체 2개 파일 중 1개"));
    assert!(!body.contains("unseen"));
    assert_eq!(
        router
            .oneshot(signed("pull_request", &payload))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    upstream_task.abort();
}

fn test_state(url: &str, auth: GitHubAuth) -> WebhookState {
    let http = Client::builder().no_proxy().build().unwrap();
    let github = GitHub::new(http.clone(), auth, url);
    let openai = OpenAi::new(
        http,
        HeaderValue::from_static("Bearer test-openai"),
        "test-model".into(),
        "대장처럼".into(),
        url,
    );
    WebhookState::new(SECRET.into(), Reviewer::new(github, openai))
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
