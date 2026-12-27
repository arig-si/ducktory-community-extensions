mod decide;
mod jev;
mod settings;

use std::{env, sync::Arc};

use anyhow::Result;
use ducktory_extension_sdk::{
    Connection, Decide, DecisionProvider, Decisions, Extension, Failure, HttpResult, Matara, Reply,
    RpcError, router,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

use jev::Jev;

const API_KEY: &str = "api_key";

struct Service {
    jev: Jev,
    connection: Connection,
    remove_secret: String,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, jev: Jev) -> Self {
        Self {
            jev,
            connection: Connection::new(extension_key),
            remove_secret: Uuid::new_v4().to_string(),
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
            "title": "TypeSafe AI",
            "decisionProviders": true,
            "ui": {"settings": "/settings"},
        })
    }

    async fn list_decision_providers(
        self: Arc<Self>,
        matara: Arc<Matara>,
    ) -> Result<Vec<DecisionProvider>, RpcError> {
        let Some(key) = matara.stored::<String>(API_KEY).await? else {
            return Ok(Vec::new());
        };
        Ok(match self.jev.accepts(&key).await {
            Ok(false) => Vec::new(),
            _ => decide::providers(),
        })
    }

    async fn decide(
        self: Arc<Self>,
        matara: Arc<Matara>,
        decide: Decide,
    ) -> Result<Decisions, RpcError> {
        let key = matara.stored::<String>(API_KEY).await?.ok_or_else(|| {
            RpcError::internal(
                "TypeSafe AI is not connected. An Owner adds an API key on the Settings page.",
            )
        })?;
        decide::decide(&self.jev, &key, &matara, decide).await
    }

    async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
        Ok(json!({}))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let jev = Jev::new(jev::API)?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, jev);

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("TypeSafe AI Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), settings::routes())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
