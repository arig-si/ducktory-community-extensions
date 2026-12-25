mod app;
mod github;
mod grant;
mod settings;
mod timers;
mod workbench;

use std::{env, sync::Arc};

use anyhow::Result;
use axum::{
    Router,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ducktory_extension_sdk::{Connection, Extension, Matara, Reply, RpcError};
use serde_json::{Value, json};

use app::App;
use github::GitHub;

struct Service {
    github: GitHub,
    configured_app: Option<App>,
    connection: Connection,
    nonce: String,
    timers: timers::Timers,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, github: GitHub, configured_app: Option<App>) -> Result<Self> {
        Ok(Self {
            github,
            configured_app,
            connection: Connection::new(extension_key),
            nonce: format!("{:016x}{:016x}", getrandom::u64()?, getrandom::u64()?),
            timers: timers::Timers::default(),
        })
    }

    fn matara(&self) -> HttpResult<Arc<Matara>> {
        self.connection.matara().ok_or_else(Failure::internal)
    }
}

impl Extension for Service {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn initialize(&self) -> Value {
        json!({
            "hooks": ["workbench/prepare"],
            "title": "GitHub",
            "ui": {"settings": "/settings"},
        })
    }

    async fn prepare(self: Arc<Self>, matara: Arc<Matara>, params: Value) -> Reply {
        workbench::prepare(&self, &matara, params).await
    }

    async fn timer_fired(self: Arc<Self>, matara: Arc<Matara>, params: Value) -> Reply {
        workbench::renew(&self, &matara, params).await
    }
}

#[derive(Clone, Debug)]
struct Failure(StatusCode, String);
type HttpResult<T> = std::result::Result<T, Failure>;

impl Failure {
    fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }

    fn forbidden() -> Self {
        Self(StatusCode::FORBIDDEN, "Access denied.".into())
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, message.into())
    }

    fn disconnected() -> Self {
        Self::conflict("Connect a GitHub App on Matara's Settings page first.")
    }

    fn internal() -> Self {
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The Extension could not complete the request.".into(),
        )
    }

    fn upstream() -> Self {
        Self(
            StatusCode::BAD_GATEWAY,
            "GitHub did not complete the request. Try again later.".into(),
        )
    }
}

impl From<Failure> for RpcError {
    fn from(failure: Failure) -> Self {
        Self::internal(failure.1)
    }
}

impl From<RpcError> for Failure {
    fn from(error: RpcError) -> Self {
        Self(StatusCode::BAD_GATEWAY, error.message)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

fn router(state: State) -> Router {
    ducktory_extension_sdk::router(state, settings::routes())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let github = GitHub::new(github::API)?;
    let configured_app = app::configured(&github).await?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, github, configured_app)?;

    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("GitHub Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state))).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
