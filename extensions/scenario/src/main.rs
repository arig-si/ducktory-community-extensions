mod media;
mod scenario;
mod schema;
mod settings;

use std::{env, sync::Arc};

use anyhow::Result;
use ducktory_extension_sdk::{
    Connection, Extension, Failure, GeneratedMedia, HttpResult, Matara, MediaModelDetails,
    MediaModelPage, MediaModelSearch, MediaRequest, Reply, RpcError, router,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

use scenario::{ApiKey, Scenario};

/// Where the key and its secret are in Extension storage.
const API_KEY: &str = "api_key";

struct Service {
    scenario: Scenario,
    connection: Connection,
    remove_secret: String,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, scenario: Scenario) -> Self {
        Self {
            scenario,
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
            "title": "Scenario",
            "mediaModels": true,
            "ui": {"settings": "/settings"},
        })
    }

    async fn search_media_models(
        self: Arc<Self>,
        matara: Arc<Matara>,
        search: MediaModelSearch,
    ) -> Result<MediaModelPage, RpcError> {
        media::search(&self.scenario, &stored_key(&matara).await?, search).await
    }

    async fn get_media_model(
        self: Arc<Self>,
        matara: Arc<Matara>,
        name: String,
    ) -> Result<MediaModelDetails, RpcError> {
        let key = stored_key(&matara).await?;
        Ok(media::find(&self.scenario, &key, &name).await?.details())
    }

    async fn generate_media(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: MediaRequest,
    ) -> Result<GeneratedMedia, RpcError> {
        let key = stored_key(&matara).await?;
        media::generate(&self.scenario, &key, &matara, request).await
    }

    async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
        Ok(json!({}))
    }
}

async fn stored_key(matara: &Matara) -> Result<ApiKey, RpcError> {
    matara.stored(API_KEY).await?.ok_or_else(|| {
        RpcError::internal(
            "Scenario is not connected. An Owner adds an API key on the Settings page.",
        )
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let scenario = Scenario::new(scenario::API, scenario::POLL_EVERY)?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, scenario);

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("Scenario Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), settings::routes())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
