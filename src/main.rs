mod config;
mod github;
mod github_app;
mod review;
mod webhook;

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::{Client, redirect};
use tracing_subscriber::EnvFilter;

use crate::{
    config::Config,
    github::GitHub,
    review::{OpenAi, Reviewer},
    webhook::WebhookState,
};

#[tokio::main]
async fn main() -> Result<()> {
    let config = Config::load()?;
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let http = Client::builder()
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .redirect(redirect::Policy::none())
        .build()
        .context("HTTP 클라이언트 초기화 실패")?;

    let github = GitHub::new(http.clone(), config.github_auth, "https://api.github.com");
    let openai = OpenAi::new(
        http,
        config.openai_token,
        config.openai_model,
        config.review_style,
        "https://api.openai.com",
    );
    let state = WebhookState::new(config.webhook_secret, Reviewer::new(github, openai));
    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("{}에서 서버를 시작할 수 없습니다", config.bind_addr))?;

    tracing::info!(address = %listener.local_addr()?, "webhook server listening");
    axum::serve(listener, webhook::router(state))
        .await
        .context("웹훅 서버 종료")
}
