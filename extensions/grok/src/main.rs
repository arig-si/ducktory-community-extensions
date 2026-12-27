mod grok;
mod inference;
mod media;
mod models;
mod session;
mod settings;
mod web;
mod x_search;

use std::{env, sync::Arc};

use anyhow::Result;
use axum::Router;
use ducktory_extension_sdk::{
    Connection, Extension, Failure, GeneratedMedia, HttpResult, Matara, MediaKind, MediaModel,
    MediaModelDetails, MediaRequest, Reply, RpcError, Tool, ToolCall, WebProvider, WebSearch,
    WebSearchResults, router,
};
use openidconnect::CsrfToken;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Mutex};

use grok::Grok;
use session::Attempt;

struct Service {
    grok: Grok,
    connection: Connection,
    attempt: Mutex<Option<Attempt>>,
    /// Held while the stored session changes: each refresh token works once.
    session: Mutex<()>,
    sign_out_state: CsrfToken,
    inference_secret: Vec<u8>,
}

type State = Arc<Service>;

impl Service {
    fn new(extension_key: String, grok: Grok) -> Self {
        Self {
            grok,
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
            "mediaModels": true,
            "webProviders": true,
            "tools": true,
            "title": "Grok",
            "ui": {"settings": "/settings"},
            "routes": [{"path": "/v1/responses", "public": true}],
        })
    }

    async fn get_inference(self: Arc<Self>, matara: Arc<Matara>, params: Value) -> Reply {
        inference::get(&self, &matara, params).await
    }

    async fn list_media_models(
        self: Arc<Self>,
        _matara: Arc<Matara>,
        kind: Option<MediaKind>,
    ) -> Result<Vec<MediaModel>, RpcError> {
        Ok(models::list(kind))
    }

    async fn get_media_model(
        self: Arc<Self>,
        _matara: Arc<Matara>,
        name: String,
    ) -> Result<MediaModelDetails, RpcError> {
        Ok(media::model(&name)?.details())
    }

    async fn generate_media(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: MediaRequest,
    ) -> Result<GeneratedMedia, RpcError> {
        media::generate(&self, &matara, request).await
    }

    async fn list_web_providers(
        self: Arc<Self>,
        matara: Arc<Matara>,
    ) -> Result<Vec<WebProvider>, RpcError> {
        web::providers(&self, &matara).await
    }

    async fn search_web(
        self: Arc<Self>,
        matara: Arc<Matara>,
        search: WebSearch,
    ) -> Result<WebSearchResults, RpcError> {
        web::search(&self, &matara, search).await
    }

    async fn list_tools(self: Arc<Self>, matara: Arc<Matara>) -> Result<Vec<Tool>, RpcError> {
        x_search::tools(&self, &matara).await
    }

    async fn call_tool(
        self: Arc<Self>,
        matara: Arc<Matara>,
        call: ToolCall,
    ) -> Result<Value, RpcError> {
        x_search::call(&self, &matara, call).await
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
    let grok = Grok::new(grok::ISSUER, grok::API, grok::POLL_EVERY)?;
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, grok);

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("Grok Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), routes())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
