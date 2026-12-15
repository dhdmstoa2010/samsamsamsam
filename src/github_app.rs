use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use reqwest::{Client, StatusCode, header, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Installation {
    pub id: u64,
    pub repository_id: u64,
}

#[derive(Clone)]
pub struct GitHubApp {
    issuer: String,
    signing_key: EncodingKey,
}

#[derive(Serialize)]
struct AppClaims<'a> {
    iss: &'a str,
    iat: u64,
    exp: u64,
}

#[derive(Deserialize)]
struct InstallationToken {
    token: String,
}

impl GitHubApp {
    pub fn new(issuer: String, private_key: &[u8]) -> Result<Self> {
        let signing_key = EncodingKey::from_rsa_pem(private_key)
            .context("GitHub App의 RSA PEM 파일을 확인하세요")?;
        Ok(Self {
            issuer,
            signing_key,
        })
    }

    pub async fn installation_token(
        &self,
        http: &Client,
        base_url: &str,
        installation: Installation,
    ) -> Result<HeaderValue> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let jwt = encode(
            &Header::new(Algorithm::RS256),
            &AppClaims {
                iss: &self.issuer,
                iat: now.saturating_sub(60),
                exp: now + 9 * 60,
            },
            &self.signing_key,
        )
        .context("GitHub App JWT 서명 실패")?;

        let response = http
            .post(format!(
                "{base_url}/app/installations/{}/access_tokens",
                installation.id
            ))
            .header(header::AUTHORIZATION, bearer_token(&jwt)?)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .json(&json!({
                "repository_ids": [installation.repository_id],
                "permissions": { "pull_requests": "write" }
            }))
            .send()
            .await
            .context("GitHub App 설치 토큰 요청 실패")?;
        ensure!(
            response.status() == StatusCode::CREATED,
            "GitHub App 설치 토큰 발급 실패 (HTTP {})",
            response.status()
        );
        let credentials: InstallationToken = response
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("GitHub App 설치 토큰 응답을 해석할 수 없습니다"))?;
        bearer_token(&credentials.token)
    }
}

fn bearer_token(token: &str) -> Result<HeaderValue> {
    ensure!(!token.is_empty(), "GitHub App 인증 토큰이 비어 있습니다");
    let mut header = HeaderValue::from_str(&format!("Bearer {token}"))
        .context("GitHub App 인증 토큰 형식이 잘못되었습니다")?;
    header.set_sensitive(true);
    Ok(header)
}
