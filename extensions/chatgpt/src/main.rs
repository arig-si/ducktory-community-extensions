mod callback;
mod chatgpt;
mod session;
mod settings;

use std::{env, sync::Arc};

use anyhow::{Context, Result};
use ducktory_extension_sdk::{Connection, Extension, Failure, HttpResult, Matara, Reply, router};
use openidconnect::CsrfToken;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Mutex};

use chatgpt::{Attempt, ChatGpt};

const DEFAULT_CALLBACK_PORT: u16 = 14155;

struct Service {
    chatgpt: ChatGpt,
    connection: Connection,
    attempt: Mutex<Option<Attempt>>,
    /// Held while the stored session changes: each refresh token works once.
    session: Mutex<()>,
    sign_out_state: CsrfToken,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, chatgpt: ChatGpt) -> Self {
        Self {
            chatgpt,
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
        })
    }

    async fn timer_fired(self: Arc<Self>, matara: Arc<Matara>, _params: Value) -> Reply {
        session::current(&self, &matara).await?;
        Ok(json!({}))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let callback_port = match env::var("MATARA_CHATGPT_CALLBACK_PORT") {
        Ok(port) => port
            .parse()
            .context("invalid MATARA_CHATGPT_CALLBACK_PORT")?,
        Err(_) => DEFAULT_CALLBACK_PORT,
    };
    let chatgpt = ChatGpt::new(chatgpt::ISSUER, callback_port)?;
    let state = Arc::new(Service::new(env::var("MATARA_EXTENSION_KEY")?, chatgpt));

    let extension = TcpListener::bind("0.0.0.0:8080").await?;
    let callback = TcpListener::bind(("0.0.0.0", callback_port)).await?;
    tracing::info!("ChatGPT Extension listening on port 8080, for the browser on {callback_port}");
    tokio::try_join!(
        axum::serve(extension, router(state.clone(), settings::routes())),
        axum::serve(callback, callback::router(state)),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
