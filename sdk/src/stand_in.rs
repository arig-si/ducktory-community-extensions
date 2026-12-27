use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::put,
};
use serde_json::{Value, json};

type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

/// For tests: the files of one Workbench, and Matara's object storage with the answers to
/// `file/read`, `file/upload` and `file/write`.
pub struct StandInFiles {
    address: SocketAddr,
    places: AtomicU64,
    stored: Files,
    workbench: Files,
}

impl StandInFiles {
    pub async fn start() -> Self {
        let stored = Files::default();
        let router = Router::new()
            .route("/{name}", put(store).get(fetch))
            .layer(DefaultBodyLimit::disable())
            .with_state(stored.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a free port");
        let address = listener.local_addr().expect("the port");
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self {
            address,
            places: AtomicU64::new(1),
            stored,
            workbench: Files::default(),
        }
    }

    /// Puts a file into the Workbench.
    pub fn put(&self, path: &str, data: &[u8]) {
        let mut workbench = self.workbench.lock().expect("the Workbench's files");
        workbench.insert(path.into(), data.into());
    }

    /// The Workbench's file at `path`.
    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        let workbench = self.workbench.lock().expect("the Workbench's files");
        workbench.get(path).cloned()
    }

    /// Matara's reply to `message`, when it is one of the file requests.
    pub fn reply(&self, message: &Value) -> Option<Value> {
        let params = &message["params"];
        let outcome = match message["method"].as_str()? {
            "file/read" => self.read(params["path"].as_str()?),
            "file/upload" => {
                let url = self.url();
                Ok(json!({"to": url, "from": url}))
            }
            "file/write" => self.write(params["path"].as_str()?, params["from"].as_str()?),
            _ => return None,
        };
        let mut reply = json!({"jsonrpc": "2.0", "id": message["id"]});
        match outcome {
            Ok(result) => reply["result"] = result,
            Err(reason) => {
                reply["error"] =
                    json!({"code": -32008, "message": "Transfer failed", "data": reason})
            }
        }
        Some(reply)
    }

    fn url(&self) -> String {
        let place = self.places.fetch_add(1, Ordering::Relaxed);
        format!("http://{}/{place}", self.address)
    }

    fn read(&self, path: &str) -> Result<Value, String> {
        let data = self.file(path).ok_or(format!("{path} is not a file"))?;
        let url = self.url();
        let bytes = data.len();
        let mut stored = self.stored.lock().expect("the stored files");
        stored.insert(url.rsplit('/').next().unwrap_or_default().into(), data);
        Ok(json!({"url": url, "bytes": bytes}))
    }

    fn write(&self, path: &str, from: &str) -> Result<Value, String> {
        let name = from.rsplit('/').next().unwrap_or_default();
        let stored = self.stored.lock().expect("the stored files");
        let data = stored
            .get(name)
            .ok_or("the address answered 404 Not Found")?;
        self.put(path, data);
        Ok(json!({}))
    }
}

async fn store(State(stored): State<Files>, Path(name): Path<String>, body: Bytes) {
    stored
        .lock()
        .expect("the stored files")
        .insert(name, body.into());
}

async fn fetch(
    State(stored): State<Files>,
    Path(name): Path<String>,
) -> Result<Vec<u8>, StatusCode> {
    let stored = stored.lock().expect("the stored files");
    stored.get(&name).cloned().ok_or(StatusCode::NOT_FOUND)
}
