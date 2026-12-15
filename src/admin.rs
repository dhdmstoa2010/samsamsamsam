use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::webhook::{WebhookState, valid_repository_segment};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct Notifier {
    target: Option<(Client, String)>,
}

impl Notifier {
    pub fn new(http: Client, url: Option<String>) -> Self {
        Self {
            target: url.map(|url| (http, url)),
        }
    }

    pub fn disabled() -> Self {
        Self { target: None }
    }

    pub async fn send(&self, text: &str) {
        let Some((http, url)) = &self.target else {
            return;
        };

        let result = http
            .post(url)
            .json(&json!({ "text": text, "content": text }))
            .send()
            .await
            .and_then(|response| response.error_for_status());
        if let Err(error) = result {
            tracing::warn!(error = %error.without_url(), "승인 요청 알림 전송 실패");
        }
    }
}

pub fn routes() -> Router<WebhookState> {
    Router::new()
        .route("/admin/requests", get(list_requests))
        .route("/admin/{action}/{owner}", post(decide))
}

async fn list_requests(
    State(state): State<WebhookState>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    authorize(&state, &headers)?;
    Ok(Json(state.reviewer.store().snapshot()))
}

async fn decide(
    State(state): State<WebhookState>,
    headers: HeaderMap,
    Path((action, owner)): Path<(String, String)>,
) -> Result<Json<Value>, StatusCode> {
    authorize(&state, &headers)?;
    if !valid_repository_segment(&owner) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !state.reviewer.store().decide(&action, &owner) {
        return Err(StatusCode::NOT_FOUND);
    }

    tracing::info!(%action, %owner, "접근 권한 변경");
    Ok(Json(
        json!({ "ok": true, "action": action, "owner": owner }),
    ))
}

fn authorize(state: &WebhookState, headers: &HeaderMap) -> Result<(), StatusCode> {
    let Some(expected) = state.admin_token() else {
        return Err(StatusCode::NOT_FOUND);
    };

    let header = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    if admin_authorized(expected, header) {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

fn admin_authorized(expected: &[u8], header: Option<&str>) -> bool {
    let Some(given) = header.and_then(|value| value.strip_prefix("Bearer ")) else {
        return false;
    };
    let Ok(mut left) = HmacSha256::new_from_slice(given.as_bytes()) else {
        return false;
    };
    let Ok(mut right) = HmacSha256::new_from_slice(expected) else {
        return false;
    };
    left.update(b"admin");
    right.update(b"admin");
    left.verify_slice(&right.finalize().into_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_bearer_token_is_accepted() {
        let token = b"0123456789abcdef";
        assert!(admin_authorized(token, Some("Bearer 0123456789abcdef")));
        assert!(!admin_authorized(token, Some("Bearer 0123456789abcdeg")));
        assert!(!admin_authorized(token, Some("0123456789abcdef")));
        assert!(!admin_authorized(token, Some("Bearer ")));
        assert!(!admin_authorized(token, None));
    }
}
