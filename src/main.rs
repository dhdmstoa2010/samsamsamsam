mod admin;
mod chat;
mod config;
mod context;
mod github;
mod github_app;
mod repo_config;
mod review;
mod state;
mod webhook;

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::{Client, redirect};
use tracing_subscriber::EnvFilter;

use crate::{
    admin::Notifier,
    config::Config,
    github::GitHub,
    review::{Llm, Provider, Reviewer},
    state::Store,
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

    let store = Store::load(
        &config.state_file,
        config.access_mode,
        &config.approved_owners,
    )?;
    let github = GitHub::new(http.clone(), config.github_auth, "https://api.github.com");
    let llm_url = match config.llm_provider {
        Provider::OpenAi => "https://api.openai.com",
        Provider::Gemini => "https://generativelanguage.googleapis.com",
    };
    let llm = Llm::new(
        http.clone(),
        config.llm_token,
        config.llm_model,
        config.review_style,
        llm_url,
    )
    .with_provider(config.llm_provider);
    let reviewer = Reviewer::new(github, llm, store)
        .with_notifier(Notifier::new(http, config.notify_url))
        .with_features(config.features);
    let state =
        WebhookState::new(config.webhook_secret, reviewer).with_admin_token(config.admin_token);
    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("{}에서 서버를 시작할 수 없습니다", config.bind_addr))?;

    tracing::info!(address = %listener.local_addr()?, "webhook server listening");
    axum::serve(listener, webhook::router(state))
        .await
        .context("웹훅 서버 종료")
}
