use std::{env, fs, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result, ensure};
use reqwest::header::HeaderValue;

use crate::{
    github::GitHubAuth,
    github_app::GitHubApp,
    review::{Features, Provider},
    state::AccessMode,
};

const DEFAULT_OPENAI_MODEL: &str = "gpt-6.2-sol";
const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash";
const DEFAULT_REVIEW_STYLE: &str = "한국어로 하이텐션을 유지하고 PR 작성자를 '대장'이라고 불러라. 기술적인 내용은 정확하고 간결하게 써라.";
const MIN_ADMIN_TOKEN_CHARS: usize = 16;

pub struct Config {
    pub bind_addr: SocketAddr,
    pub webhook_secret: String,
    pub github_auth: GitHubAuth,
    pub llm_provider: Provider,
    pub llm_token: HeaderValue,
    pub llm_model: String,
    pub review_style: String,
    pub access_mode: AccessMode,
    pub admin_token: Option<String>,
    pub approved_owners: Vec<String>,
    pub notify_url: Option<String>,
    pub state_file: PathBuf,
    pub features: Features,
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
        let features = Features {
            repo_context: flag("REPO_CONTEXT", true)?,
            check_annotations: flag("CHECK_ANNOTATIONS", true)?,
        };
        let auth_mode = optional("GITHUB_AUTH_MODE", "pat");
        let github_auth = match auth_mode.as_str() {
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
                GitHubAuth::App(
                    GitHubApp::new(issuer, &private_key)?
                        .with_read_access(features.repo_context, features.check_annotations),
                )
            }
            _ => anyhow::bail!("GITHUB_AUTH_MODE에는 app 또는 pat를 지정하세요"),
        };
        let llm_provider = match optional("LLM_PROVIDER", "openai").as_str() {
            "openai" => Provider::OpenAi,
            "gemini" => Provider::Gemini,
            _ => anyhow::bail!("LLM_PROVIDER에는 openai 또는 gemini를 지정하세요"),
        };
        let (llm_token, llm_model) = match llm_provider {
            Provider::OpenAi => (
                secret_header(
                    "OPENAI_API_KEY",
                    format!("Bearer {}", required("OPENAI_API_KEY")?),
                )?,
                optional("OPENAI_MODEL", DEFAULT_OPENAI_MODEL),
            ),
            Provider::Gemini => {
                let model = optional("GEMINI_MODEL", DEFAULT_GEMINI_MODEL);
                ensure!(
                    valid_model_name(&model),
                    "GEMINI_MODEL에는 영문, 숫자, '-', '_', '.'만 사용할 수 있습니다"
                );
                (
                    secret_header("GEMINI_API_KEY", required("GEMINI_API_KEY")?)?,
                    model,
                )
            }
        };

        let default_access = if auth_mode == "app" {
            "approval"
        } else {
            "open"
        };
        let access_mode = match optional("ACCESS_MODE", default_access).as_str() {
            "open" => AccessMode::Open,
            "approval" => AccessMode::Approval,
            _ => anyhow::bail!("ACCESS_MODE에는 open 또는 approval을 지정하세요"),
        };
        let admin_token = env::var("ADMIN_TOKEN")
            .ok()
            .filter(|token| !token.trim().is_empty());
        if let Some(token) = &admin_token {
            ensure!(
                token.chars().count() >= MIN_ADMIN_TOKEN_CHARS,
                "ADMIN_TOKEN은 {MIN_ADMIN_TOKEN_CHARS}자 이상이어야 합니다"
            );
        }
        ensure!(
            access_mode == AccessMode::Open || admin_token.is_some(),
            "approval 모드에는 ADMIN_TOKEN이 필요합니다"
        );

        Ok(Self {
            bind_addr,
            webhook_secret,
            github_auth,
            llm_provider,
            llm_token,
            llm_model,
            review_style: optional("REVIEW_STYLE", DEFAULT_REVIEW_STYLE),
            access_mode,
            admin_token,
            approved_owners: optional("APPROVED_OWNERS", "")
                .split(',')
                .map(|owner| owner.trim().to_owned())
                .filter(|owner| !owner.is_empty())
                .collect(),
            notify_url: env::var("ADMIN_NOTIFY_URL")
                .ok()
                .filter(|url| !url.trim().is_empty()),
            state_file: PathBuf::from(optional("STATE_FILE", "state.json")),
            features,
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

fn valid_model_name(model: &str) -> bool {
    !model.is_empty()
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn flag(name: &str, default: bool) -> Result<bool> {
    match optional(name, if default { "true" } else { "false" }).as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => anyhow::bail!("{name}에는 true 또는 false를 지정하세요"),
    }
}

fn secret_header(name: &str, value: String) -> Result<HeaderValue> {
    let mut header = HeaderValue::from_str(&value)
        .with_context(|| format!("{name}에 HTTP 헤더에서 사용할 수 없는 문자가 있습니다"))?;
    header.set_sensitive(true);
    Ok(header)
}
