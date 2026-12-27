mod image;
mod openai;
mod settings;
mod web;

use std::{env, sync::Arc};

use anyhow::Result;
use ducktory_extension_sdk::{
    Connection, Extension, Failure, GeneratedMedia, HttpResult, Matara, MediaKind, MediaModel,
    MediaModelDetails, MediaRequest, Reply, RpcError, WebProvider, WebSearch, WebSearchResults,
    router,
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
            "mediaModels": true,
            "webProviders": true,
            "ui": {"settings": "/settings"},
        })
    }

    async fn list_media_models(
        self: Arc<Self>,
        matara: Arc<Matara>,
        kind: Option<MediaKind>,
    ) -> Result<Vec<MediaModel>, RpcError> {
        stored_key(&matara).await?;
        Ok(image::models(kind))
    }

    async fn get_media_model(
        self: Arc<Self>,
        _matara: Arc<Matara>,
        name: String,
    ) -> Result<MediaModelDetails, RpcError> {
        image::model(&name)
    }

    async fn generate_media(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: MediaRequest,
    ) -> Result<GeneratedMedia, RpcError> {
        let key = stored_key(&matara).await?;
        image::generate(&self.openai, &key, &matara, request).await
    }

    async fn list_web_providers(
        self: Arc<Self>,
        matara: Arc<Matara>,
    ) -> Result<Vec<WebProvider>, RpcError> {
        Ok(match matara.stored::<String>(API_KEY).await? {
            Some(_) => web::providers(),
            None => Vec::new(),
        })
    }

    async fn search_web(
        self: Arc<Self>,
        matara: Arc<Matara>,
        search: WebSearch,
    ) -> Result<WebSearchResults, RpcError> {
        let key = stored_key(&matara).await?;
        web::search(&self.openai, &key, &search.query, search.limit).await
    }

    async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
        Ok(json!({}))
    }
}

async fn stored_key(matara: &Matara) -> Result<String, RpcError> {
    matara.stored(API_KEY).await?.ok_or_else(|| {
        RpcError::internal(
            "OpenAI is not connected. An Owner adds an API key on the Settings page.",
        )
    })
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
