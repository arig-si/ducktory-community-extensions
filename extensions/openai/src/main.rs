mod image;
mod openai;
mod settings;

use std::{env, sync::Arc};

use anyhow::Result;
use ducktory_extension_sdk::{
    Connection, Extension, Failure, GeneratedImage, HttpResult, ImageRequest, Matara, Model, Reply,
    RpcError, router,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

use openai::OpenAi;

/// Where the key is in Extension storage.
const API_KEY: &str = "api_key";

struct Service {
    openai: OpenAi,
    connection: Connection,
    remove_secret: String,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, openai: OpenAi) -> Self {
        Self {
            openai,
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
            "title": "OpenAI",
            "ui": {"settings": "/settings"},
        })
    }

    fn models(&self) -> Vec<Model> {
        image::models()
    }

    async fn generate_image(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: ImageRequest,
    ) -> Result<GeneratedImage, RpcError> {
        let key: String = matara.stored(API_KEY).await?.ok_or_else(|| {
            RpcError::internal(
                "OpenAI is not connected. An Owner adds an API key on the Settings page.",
            )
        })?;
        image::generate(&self.openai, &key, &matara, request).await
    }

    async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
        Ok(json!({}))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let openai = OpenAi::new(openai::API)?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, openai);

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("OpenAI Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), settings::routes())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
