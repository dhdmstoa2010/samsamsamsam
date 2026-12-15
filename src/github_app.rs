use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use reqwest::{Client, Response, StatusCode, header, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Installation {
    pub id: u64,
    pub repository_id: u64,
}

#[derive(Clone)]
pub struct GitHubApp {
    issuer: String,
    signing_key: EncodingKey,
    read_contents: bool,
    read_checks: bool,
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

#[derive(Deserialize)]
struct AppInfo {
    slug: String,
}

impl GitHubApp {
    pub fn new(issuer: String, private_key: &[u8]) -> Result<Self> {
        let signing_key = EncodingKey::from_rsa_pem(private_key)
            .context("GitHub App의 RSA PEM 파일을 확인하세요")?;
        Ok(Self {
            issuer,
            signing_key,
            read_contents: false,
            read_checks: false,
        })
    }

    pub fn with_read_access(mut self, contents: bool, checks: bool) -> Self {
        self.read_contents = contents;
        self.read_checks = checks;
        self
    }

    pub async fn slug(&self, http: &Client, base_url: &str) -> Result<String> {
        let response = http
            .get(format!("{base_url}/app"))
            .header(header::AUTHORIZATION, self.jwt()?)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .send()
            .await
            .context("GitHub App 정보 요청 실패")?
            .error_for_status()
            .context("GitHub App 정보 조회 실패")?;
        let info: AppInfo = response
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("GitHub App 정보 응답을 해석할 수 없습니다"))?;
        Ok(info.slug)
    }

    pub async fn installation_token(
        &self,
        http: &Client,
        base_url: &str,
        installation: Installation,
    ) -> Result<HeaderValue> {
        let jwt = self.jwt()?;
        let extended = self.read_contents || self.read_checks;
        let mut response = self
            .token_request(
                http,
                base_url,
                installation,
                &jwt,
                self.permissions(extended),
            )
            .await?;
        if extended && response.status() == StatusCode::UNPROCESSABLE_ENTITY {
            tracing::warn!("GitHub App에 읽기 권한이 없어 기본 권한으로 다시 요청합니다");
            response = self
                .token_request(http, base_url, installation, &jwt, self.permissions(false))
                .await?;
        }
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

    fn permissions(&self, extended: bool) -> Value {
        let mut permissions = json!({ "pull_requests": "write" });
        if extended && self.read_contents {
            permissions["contents"] = json!("read");
        }
        if extended && self.read_checks {
            permissions["checks"] = json!("read");
        }
        permissions
    }

    async fn token_request(
        &self,
        http: &Client,
        base_url: &str,
        installation: Installation,
        jwt: &HeaderValue,
        permissions: Value,
    ) -> Result<Response> {
        http.post(format!(
            "{base_url}/app/installations/{}/access_tokens",
            installation.id
        ))
        .header(header::AUTHORIZATION, jwt.clone())
        .header(header::ACCEPT, "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .json(&json!({
            "repository_ids": [installation.repository_id],
            "permissions": permissions
        }))
        .send()
        .await
        .context("GitHub App 설치 토큰 요청 실패")
    }

    fn jwt(&self) -> Result<HeaderValue> {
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
        bearer_token(&jwt)
    }
}

fn bearer_token(token: &str) -> Result<HeaderValue> {
    ensure!(!token.is_empty(), "GitHub App 인증 토큰이 비어 있습니다");
    let mut header = HeaderValue::from_str(&format!("Bearer {token}"))
        .context("GitHub App 인증 토큰 형식이 잘못되었습니다")?;
    header.set_sensitive(true);
    Ok(header)
}
