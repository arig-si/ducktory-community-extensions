mod moli;
mod page;

use std::{env, sync::Arc};

use anyhow::Result;
use axum::Router;
use ducktory_extension_sdk::{
    Connection, Extension, Matara, Reply, RpcError, WebFetch, WebPage, WebProvider, router,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use moli::Moli;

const PROVIDER: &str = "moli";
/// Where the image keeps the Moli binary.
const BINARY: &str = "/opt/moli/moli";

struct Service {
    moli: Moli,
    connection: Connection,
}

impl Service {
    fn new(extension_key: String, moli: Moli) -> Self {
        Self {
            moli,
            connection: Connection::new(extension_key),
        }
    }
}

impl Extension for Service {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn initialize(&self) -> Value {
        json!({"hooks": [], "title": "Moli", "webProviders": true})
    }

    async fn list_web_providers(
        self: Arc<Self>,
        _matara: Arc<Matara>,
    ) -> Result<Vec<WebProvider>, RpcError> {
        Ok(vec![WebProvider {
            name: PROVIDER.into(),
            search: false,
            fetch: true,
        }])
    }

    async fn fetch_web_page(
        self: Arc<Self>,
        matara: Arc<Matara>,
        fetch: WebFetch,
    ) -> Result<WebPage, RpcError> {
        let rendered = self.moli.render(&fetch.url).await?;
        page::answer(&matara, &fetch.workbench_id, rendered).await
    }

    async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
        Ok(json!({}))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let state = Service::new(env::var("MATARA_EXTENSION_KEY")?, Moli::new(BINARY));

    let listener = TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("Moli Extension listening on port 8080");
    axum::serve(listener, router(Arc::new(state), Router::new())).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
