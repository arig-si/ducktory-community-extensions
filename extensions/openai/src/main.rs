mod image;
mod openai;
mod settings;

use std::{env, sync::Arc};

use anyhow::Result;
use ducktory_extension_sdk::{
    Connection, Extension, GeneratedImage, ImageRequest, Matara, Model, Reply, RpcError, router,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use openai::OpenAi;

struct Service {
    openai: Option<OpenAi>,
    connection: Connection,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, openai: Option<OpenAi>) -> Self {
        Self {
            openai,
            connection: Connection::new(extension_key),
        }
    }
}

impl Extension for Service {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn initialize(&self) -> Value {
        json!({
            "hooks": [],
            "title": "OpenAI",
            "ui": {"settings": "/settings"},
        })
    }

    /// None without a key, so agents are not offered a model that cannot answer.
    fn models(&self) -> Vec<Model> {
        self.openai
            .as_ref()
            .map(|_| image::models())
            .unwrap_or_default()
    }

    async fn generate_image(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: ImageRequest,
    ) -> Result<GeneratedImage, RpcError> {
        let openai = self
            .openai
            .as_ref()
            .ok_or_else(|| RpcError::internal("No OpenAI API key is set."))?;
        image::generate(openai, &matara, request).await
    }

    async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
        Ok(json!({}))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let openai = env::var("OPENAI_API_KEY")
        .ok()
        .filter(|key| !key.is_empty())
        .map(|key| OpenAi::new(openai::API, key))
        .transpose()?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, openai);

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("OpenAI Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), settings::routes())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
