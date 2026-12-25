mod chatgpt;
mod inference;
mod session;
mod settings;

use std::{env, sync::Arc};

use anyhow::Result;
use axum::Router;
use ducktory_extension_sdk::{Connection, Extension, Failure, HttpResult, Matara, Reply, router};
use openidconnect::CsrfToken;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Mutex};

use chatgpt::{Attempt, ChatGpt};

struct Service {
    chatgpt: ChatGpt,
    connection: Connection,
    attempt: Mutex<Option<Attempt>>,
    /// Held while the stored session changes: each refresh token works once.
    session: Mutex<()>,
    sign_out_state: CsrfToken,
    inference_secret: Vec<u8>,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, chatgpt: ChatGpt) -> Self {
        Self {
            chatgpt,
            inference_secret: extension_key.clone().into_bytes(),
            connection: Connection::new(extension_key),
            attempt: Mutex::default(),
            session: Mutex::default(),
            sign_out_state: CsrfToken::new_random(),
        }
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
            "hooks": [],
            "title": "ChatGPT",
            "ui": {"settings": "/settings"},
            "routes": [
                {"path": "/return", "public": true},
                {"path": "/v1/responses", "public": true, "methods": ["POST"]},
            ],
        })
    }

    async fn open_inference(self: Arc<Self>, matara: Arc<Matara>, params: Value) -> Reply {
        inference::open(&self, &matara, params).await
    }

    async fn timer_fired(self: Arc<Self>, matara: Arc<Matara>, _params: Value) -> Reply {
        session::current(&self, &matara).await?;
        Ok(json!({}))
    }
}

fn routes() -> Router<State> {
    settings::routes().merge(inference::routes())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let chatgpt = ChatGpt::new(
        &env::var("OPENAI_ISSUER").unwrap_or(chatgpt::ISSUER.into()),
        &env::var("OPENAI_API").unwrap_or(chatgpt::API.into()),
    )?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, chatgpt);

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("ChatGPT Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), routes())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
