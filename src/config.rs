use std::{env, fs, net::SocketAddr};

use anyhow::{Context, Result, ensure};
use reqwest::header::HeaderValue;

use crate::{github::GitHubAuth, github_app::GitHubApp};

const DEFAULT_MODEL: &str = "gpt-6.2-sol";
const DEFAULT_REVIEW_STYLE: &str = "한국어로 하이텐션을 유지하고 PR 작성자를 '대장'이라고 불러라. 기술적인 내용은 정확하고 간결하게 써라.";

pub struct Config {
    pub bind_addr: SocketAddr,
    pub webhook_secret: String,
    pub github_auth: GitHubAuth,
    pub openai_token: HeaderValue,
    pub openai_model: String,
    pub review_style: String,
}

impl Config {
    pub fn load() -> Result<Self> {
        match dotenvy::from_path(".env") {
            Ok(()) => {}
            Err(dotenvy::Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => anyhow::bail!(".env를 읽을 수 없습니다. 파일 형식과 접근 권한을 확인하세요."),
        }

        let bind_addr = optional("BIND_ADDR", "127.0.0.1:3000")
            .parse()
            .context("BIND_ADDR에는 IP:포트 형식의 주소가 필요합니다")?;
        let webhook_secret = required("GITHUB_WEBHOOK_SECRET")?;
        let github_auth = match optional("GITHUB_AUTH_MODE", "pat").as_str() {
            "pat" => GitHubAuth::Pat(secret_header(
                "GITHUB_TOKEN",
                format!("Bearer {}", required("GITHUB_TOKEN")?),
            )?),
            "app" => {
                let issuer = match env::var("GITHUB_APP_CLIENT_ID") {
                    Ok(client_id) if !client_id.trim().is_empty() => client_id,
                    _ => required("GITHUB_APP_ID")?,
                };
                let key_path = required("GITHUB_APP_PRIVATE_KEY_PATH")?;
                let private_key = fs::read(key_path)
                    .context("GITHUB_APP_PRIVATE_KEY_PATH의 PEM 파일을 열 수 없습니다")?;
                GitHubAuth::App(GitHubApp::new(issuer, &private_key)?)
            }
            _ => anyhow::bail!("GITHUB_AUTH_MODE에는 app 또는 pat를 지정하세요"),
        };
        let openai_token = secret_header(
            "OPENAI_API_KEY",
            format!("Bearer {}", required("OPENAI_API_KEY")?),
        )?;

        Ok(Self {
            bind_addr,
            webhook_secret,
            github_auth,
            openai_token,
            openai_model: optional("OPENAI_MODEL", DEFAULT_MODEL),
            review_style: optional("REVIEW_STYLE", DEFAULT_REVIEW_STYLE),
        })
    }
}

fn required(name: &str) -> Result<String> {
    let value = env::var(name).with_context(|| format!("{name} 환경변수가 필요합니다"))?;
    ensure!(!value.trim().is_empty(), "{name}이 비어 있습니다");
    Ok(value)
}

fn optional(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn secret_header(name: &str, value: String) -> Result<HeaderValue> {
    let mut header = HeaderValue::from_str(&value)
        .with_context(|| format!("{name}에 HTTP 헤더에서 사용할 수 없는 문자가 있습니다"))?;
    header.set_sensitive(true);
    Ok(header)
}
