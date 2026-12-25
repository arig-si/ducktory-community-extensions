use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::{
        Request, State as ExtractState,
        ws::{
            CloseFrame, Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection,
        },
    },
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinSet,
};

use crate::image::{GeneratedImage, ImageRequest, Model};

const PROTOCOL_VERSION: i64 = 1;
const MAX_MESSAGE_BYTES: usize = 8_000_000;
const SILENCE_LIMIT: Duration = Duration::from_secs(90);
const STORAGE_TIMEOUT: Duration = Duration::from_secs(10);
const WORK_ITEM_TIMEOUT: Duration = Duration::from_secs(10);
const TIMER_TIMEOUT: Duration = Duration::from_secs(30);
/// Longer than Matara waits for the Workbench's provider.
const FILE_TIMEOUT: Duration = Duration::from_secs(4 * 60);

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32000;
pub const UNKNOWN_WORKBENCH: i64 = -32004;

const PROTOCOL_FAULT: u16 = 1002;
const UNSUPPORTED_DATA: u16 = 1003;
const TOO_LARGE: u16 = 1009;
const NORMAL_CLOSURE: u16 = 1000;

#[derive(Debug)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: message.into(),
        }
    }
}

pub type Reply = Result<Value, RpcError>;

pub trait Extension: Send + Sync + 'static {
    fn connection(&self) -> &Connection;

    /// The `initialize` result without `protocolVersion` and `models`.
    fn initialize(&self) -> Value;

    fn models(&self) -> Vec<Model> {
        Vec::new()
    }

    fn prepare(
        self: Arc<Self>,
        matara: Arc<Matara>,
        params: Value,
    ) -> impl Future<Output = Reply> + Send {
        let _ = (matara, params);
        async { Ok(json!({})) }
    }

    /// Answers `inference/get`.
    fn get_inference(
        self: Arc<Self>,
        matara: Arc<Matara>,
        params: Value,
    ) -> impl Future<Output = Reply> + Send {
        let _ = (matara, params);
        async {
            Err(RpcError {
                code: METHOD_NOT_FOUND,
                message: "Method not found".into(),
            })
        }
    }

    /// Makes the image, puts it in the Workbench with [`Matara::write_file`] and answers.
    fn generate_image(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: ImageRequest,
    ) -> impl Future<Output = Result<GeneratedImage, RpcError>> + Send {
        let _ = (matara, request);
        async {
            Err(RpcError {
                code: METHOD_NOT_FOUND,
                message: "Method not found".into(),
            })
        }
    }

    fn timer_fired(
        self: Arc<Self>,
        matara: Arc<Matara>,
        params: Value,
    ) -> impl Future<Output = Reply> + Send;
}

pub struct Connection {
    key: String,
    matara: Mutex<Weak<Matara>>,
}

impl Connection {
    pub fn new(key: String) -> Self {
        Self {
            key,
            matara: Mutex::default(),
        }
    }

    pub fn matara(&self) -> Option<Arc<Matara>> {
        self.matara
            .lock()
            .expect("connection with Matara")
            .upgrade()
    }
}

#[derive(Deserialize)]
struct Stored<T> {
    value: T,
}

pub struct Matara {
    outgoing: mpsc::UnboundedSender<Message>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    next_id: AtomicU64,
}

impl Matara {
    pub async fn request(&self, method: &str, params: Value, limit: Duration) -> Reply {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .expect("pending requests")
            .insert(id, sender);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        match tokio::time::timeout(limit, receiver).await {
            Ok(reply) => reply
                .unwrap_or_else(|_| Err(RpcError::internal("The connection with Matara closed."))),
            Err(_) => {
                self.pending.lock().expect("pending requests").remove(&id);
                Err(RpcError::internal(format!(
                    "Matara did not answer within {} seconds.",
                    limit.as_secs()
                )))
            }
        }
    }

    pub async fn stored<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, RpcError> {
        let reply = self
            .request("storage/get", json!({"key": key}), STORAGE_TIMEOUT)
            .await?;
        let stored: Option<Stored<T>> = serde_json::from_value(reply)
            .map_err(|_| RpcError::internal("Matara sent an unreadable storage/get result."))?;
        Ok(stored.map(|stored| stored.value))
    }

    pub async fn store(&self, key: &str, value: Value, secret: bool) -> Result<(), RpcError> {
        let params = json!({"key": key, "value": value, "secret": secret});
        self.request("storage/set", params, STORAGE_TIMEOUT).await?;
        Ok(())
    }

    pub async fn forget(&self, key: &str) -> Result<(), RpcError> {
        self.request("storage/delete", json!({"key": key}), STORAGE_TIMEOUT)
            .await?;
        Ok(())
    }

    pub async fn work_item_ended(&self, work_item: &str) -> Result<bool, RpcError> {
        self.request(
            "workItem/get",
            json!({"workItemId": work_item}),
            WORK_ITEM_TIMEOUT,
        )
        .await?["ended"]
            .as_bool()
            .ok_or_else(|| RpcError::internal("Matara sent an unreadable workItem/get result."))
    }

    pub async fn create_timer(&self, at: OffsetDateTime, payload: Value) -> Result<(), RpcError> {
        let at = at
            .replace_nanosecond(0)
            .ok()
            .and_then(|at| at.format(&Rfc3339).ok())
            .ok_or_else(|| RpcError::internal("Could not work out when the timer should fire."))?;
        self.request(
            "timer/create",
            json!({"at": at, "payload": payload}),
            TIMER_TIMEOUT,
        )
        .await
        .map_err(|error| RpcError {
            code: error.code,
            message: format!("timer/create failed: {}", error.message),
        })?;
        Ok(())
    }

    /// Has the Workbench's provider fetch `from`, an `https` URL, into `path`.
    pub async fn write_file(
        &self,
        workbench_id: &str,
        path: &str,
        from: &str,
    ) -> Result<(), RpcError> {
        let params = json!({"workbenchId": workbench_id, "path": path, "from": from});
        self.request("file/write", params, FILE_TIMEOUT).await?;
        Ok(())
    }

    fn send(&self, message: Value) {
        let _ = self
            .outgoing
            .send(Message::Text(message.to_string().into()));
    }

    fn respond(&self, id: &Value, reply: Reply) {
        match reply {
            Ok(result) => self.send(json!({"jsonrpc": "2.0", "id": id, "result": result})),
            Err(error) => self.send(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": error.code, "message": error.message},
            })),
        }
    }

    fn refuse(&self, id: &Value, code: i64, message: &str) {
        self.respond(
            id,
            Err(RpcError {
                code,
                message: message.into(),
            }),
        );
    }

    fn close(&self, code: u16) {
        let _ = self.outgoing.send(Message::Close(Some(CloseFrame {
            code,
            reason: "".into(),
        })));
    }

    fn resolve(&self, message: &serde_json::Map<String, Value>) -> Result<(), ()> {
        let result = message.get("result");
        let error = message.get("error");
        let id = message.get("id").ok_or(())?;
        let id_fits =
            id.is_string() || id.is_i64() || id.is_u64() || id.is_null() && error.is_some();
        let reply = match (result, error) {
            (Some(result), None) => Ok(result.clone()),
            (None, Some(error)) => {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Unknown error");
                Err(RpcError {
                    code: error.get("code").and_then(Value::as_i64).ok_or(())?,
                    message: match error.get("data").and_then(Value::as_str) {
                        Some(reason) => format!("{message}: {reason}"),
                        None => message.into(),
                    },
                })
            }
            _ => return Err(()),
        };
        if !id_fits || message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(());
        }
        let waiting = id
            .as_u64()
            .and_then(|id| self.pending.lock().expect("pending requests").remove(&id));
        if let Some(waiting) = waiting {
            let _ = waiting.send(reply);
        }
        Ok(())
    }
}

/// Serves the connection with Matara next to `pages`, all behind the Extension's key.
pub fn router<E: Extension>(extension: Arc<E>, pages: Router<Arc<E>>) -> Router {
    Router::new()
        .route("/matara", get(connect::<E>))
        .merge(pages)
        .layer(middleware::from_fn_with_state(
            extension.clone(),
            require_key::<E>,
        ))
        .with_state(extension)
}

async fn require_key<E: Extension>(
    ExtractState(extension): ExtractState<Arc<E>>,
    request: Request,
    next: Next,
) -> Response {
    let expected = format!("Bearer {}", extension.connection().key);
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value.as_bytes().ct_eq(expected.as_bytes()).into());
    if !authorized {
        tracing::warn!("Refused a request with a wrong Extension key");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

async fn connect<E: Extension>(
    ExtractState(extension): ExtractState<Arc<E>>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    match upgrade {
        Ok(upgrade) => upgrade
            .max_message_size(2 * MAX_MESSAGE_BYTES)
            .on_upgrade(move |socket| serve(extension, socket)),
        Err(rejection) => rejection.into_response(),
    }
}

async fn serve<E: Extension>(extension: Arc<E>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (outgoing, mut queued) = mpsc::unbounded_channel();
    let writer = tokio::spawn(async move {
        while let Some(message) = queued.recv().await {
            let last = matches!(message, Message::Close(_));
            if sink.send(message).await.is_err() || last {
                break;
            }
        }
    });
    let matara = Arc::new(Matara {
        outgoing,
        pending: Mutex::default(),
        next_id: AtomicU64::new(1),
    });
    let mut handlers = JoinSet::new();
    let mut initialized = false;

    while let Ok(Some(Ok(message))) = tokio::time::timeout(SILENCE_LIMIT, stream.next()).await {
        while handlers.try_join_next().is_some() {}
        let text = match message {
            Message::Text(text) => text,
            Message::Binary(_) => {
                matara.close(UNSUPPORTED_DATA);
                break;
            }
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => continue,
        };
        if text.len() > MAX_MESSAGE_BYTES {
            matara.close(TOO_LARGE);
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            matara.refuse(&Value::Null, PARSE_ERROR, "Parse error");
            continue;
        };
        let Value::Object(mut object) = value else {
            matara.refuse(&Value::Null, INVALID_REQUEST, "Invalid Request");
            continue;
        };
        if !object.contains_key("method")
            && (object.contains_key("result") || object.contains_key("error"))
        {
            if matara.resolve(&object).is_err() {
                matara.close(PROTOCOL_FAULT);
                break;
            }
            continue;
        }
        let id = object.remove("id");
        let valid_id = id
            .as_ref()
            .is_none_or(|id| id.is_string() || id.is_i64() || id.is_u64());
        let method = object.get("method").and_then(Value::as_str);
        let (Some(method), true, Some("2.0")) = (
            method,
            valid_id,
            object.get("jsonrpc").and_then(Value::as_str),
        ) else {
            let id = id.filter(|_| valid_id).unwrap_or(Value::Null);
            matara.refuse(&id, INVALID_REQUEST, "Invalid Request");
            continue;
        };
        let Some(id) = id else { continue };
        let method = method.to_owned();
        let params = object.remove("params").unwrap_or(Value::Null);
        match method.as_str() {
            "initialize" if !initialized => {
                match params.get("protocolVersion").and_then(Value::as_i64) {
                    Some(PROTOCOL_VERSION) => {
                        initialized = true;
                        *extension
                            .connection()
                            .matara
                            .lock()
                            .expect("connection with Matara") = Arc::downgrade(&matara);
                        let mut answer = extension.initialize();
                        answer["protocolVersion"] = json!(PROTOCOL_VERSION);
                        let models = extension.models();
                        if !models.is_empty() {
                            answer["models"] = json!(models);
                        }
                        matara.respond(&id, Ok(answer));
                        tracing::info!("Matara connected");
                    }
                    Some(_) => {
                        matara.send(json!({"jsonrpc": "2.0", "id": id, "error": {
                            "code": UNSUPPORTED_PROTOCOL_VERSION,
                            "message": "Unsupported protocol version",
                            "data": {"supported": [PROTOCOL_VERSION]},
                        }}));
                        matara.close(NORMAL_CLOSURE);
                        break;
                    }
                    None => matara.refuse(&id, INVALID_PARAMS, "Invalid params"),
                }
            }
            "initialize" => matara.refuse(&id, INVALID_REQUEST, "Invalid Request"),
            "workbench/prepare" | "inference/get" | "timer/fired" | "image/generate"
                if initialized =>
            {
                let (extension, matara) = (extension.clone(), matara.clone());
                handlers.spawn(async move {
                    let reply = match method.as_str() {
                        "timer/fired" => extension.timer_fired(matara.clone(), params).await,
                        "inference/get" => extension.get_inference(matara.clone(), params).await,
                        "image/generate" => image(extension, matara.clone(), params).await,
                        _ => extension.prepare(matara.clone(), params).await,
                    };
                    matara.respond(&id, reply);
                });
            }
            "workbench/prepare" | "inference/get" | "timer/fired" | "image/generate" => {
                matara.refuse(&id, INVALID_REQUEST, "Invalid Request")
            }
            _ => matara.refuse(&id, METHOD_NOT_FOUND, "Method not found"),
        }
    }

    handlers.shutdown().await;
    drop(matara);
    let _ = writer.await;
    tracing::info!("Matara disconnected");
}

async fn image<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let request = serde_json::from_value(params)
        .map_err(|_| RpcError::invalid_params("Matara sent an unreadable image/generate."))?;
    Ok(json!(extension.generate_image(matara, request).await?))
}

#[cfg(test)]
mod tests {
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, connect_async,
        tungstenite::{Message as Frame, client::IntoClientRequest},
    };

    use super::*;
    use crate::image::{Output, Parameters};

    struct Painter(Connection);

    impl Extension for Painter {
        fn connection(&self) -> &Connection {
            &self.0
        }

        fn initialize(&self) -> Value {
            json!({"hooks": []})
        }

        fn models(&self) -> Vec<Model> {
            vec![Model {
                name: "painter-1".into(),
                output: Output::Image,
                parameters: Parameters {
                    aspect_ratio: vec!["1:1".into(), "16:9".into()],
                    ..Default::default()
                },
            }]
        }

        async fn generate_image(
            self: Arc<Self>,
            matara: Arc<Matara>,
            request: ImageRequest,
        ) -> Result<GeneratedImage, RpcError> {
            let path = format!("{}.png", request.path);
            matara
                .write_file(&request.workbench_id, &path, "https://files.example/cat")
                .await?;
            Ok(GeneratedImage {
                path,
                media_type: "image/png".into(),
                warnings: vec!["resolution".into()],
            })
        }

        async fn timer_fired(self: Arc<Self>, _matara: Arc<Matara>, _params: Value) -> Reply {
            Ok(json!({}))
        }
    }

    struct Socket(WebSocketStream<MaybeTlsStream<TcpStream>>);

    impl Socket {
        async fn send(&mut self, message: Value) {
            self.0.send(Frame::text(message.to_string())).await.unwrap();
        }

        async fn receive(&mut self) -> Value {
            let frame = self.0.next().await.unwrap().unwrap();
            serde_json::from_str(frame.to_text().unwrap()).unwrap()
        }
    }

    async fn connected() -> (Socket, Value) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let painter = Arc::new(Painter(Connection::new("key".into())));
        tokio::spawn(async move {
            axum::serve(listener, router(painter, Router::new()))
                .await
                .unwrap()
        });
        let mut request = format!("ws://{address}/matara")
            .into_client_request()
            .unwrap();
        let bearer = "Bearer key".parse().unwrap();
        request.headers_mut().insert("authorization", bearer);
        let mut socket = Socket(connect_async(request).await.unwrap().0);
        socket
            .send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}}))
            .await;
        let announcement = socket.receive().await["result"].take();
        (socket, announcement)
    }

    async fn asked_for_an_image() -> (Socket, Value) {
        let (mut socket, _) = connected().await;
        socket
            .send(
                json!({"jsonrpc": "2.0", "id": 2, "method": "image/generate", "params": {
                    "workbenchId": "wb_1", "model": "painter-1", "prompt": "A cat",
                    "resolution": "2K", "path": "images/cat",
                }}),
            )
            .await;
        let file_write = socket.receive().await;
        (socket, file_write)
    }

    #[tokio::test]
    async fn an_extension_declares_its_models() {
        let (_socket, announcement) = connected().await;
        assert_eq!(
            announcement["models"],
            json!([{"name": "painter-1", "output": "image", "parameters": {"aspectRatio": ["1:1", "16:9"]}}])
        );
    }

    #[tokio::test]
    async fn an_image_is_answered_once_its_file_is_written() {
        let (mut socket, file_write) = asked_for_an_image().await;
        assert_eq!(file_write["method"], "file/write");
        assert_eq!(
            file_write["params"],
            json!({"workbenchId": "wb_1", "path": "images/cat.png", "from": "https://files.example/cat"})
        );
        socket
            .send(json!({"jsonrpc": "2.0", "id": file_write["id"], "result": {}}))
            .await;
        assert_eq!(
            socket.receive().await,
            json!({"jsonrpc": "2.0", "id": 2, "result": {
                "path": "images/cat.png", "mediaType": "image/png", "warnings": ["resolution"],
            }})
        );
    }

    #[tokio::test]
    async fn a_failed_transfer_answers_with_its_reason() {
        let (mut socket, file_write) = asked_for_an_image().await;
        socket
            .send(json!({"jsonrpc": "2.0", "id": file_write["id"], "error": {
                "code": -32008, "message": "Transfer failed", "data": "the server answered 403",
            }}))
            .await;
        assert_eq!(
            socket.receive().await["error"],
            json!({"code": -32008, "message": "Transfer failed: the server answered 403"})
        );
    }

    #[tokio::test]
    async fn an_unanswered_request_fails_and_is_forgotten() {
        let (outgoing, _queued) = mpsc::unbounded_channel();
        let matara = Matara {
            outgoing,
            pending: Mutex::default(),
            next_id: AtomicU64::new(1),
        };
        let error = matara
            .request("timer/create", json!({}), Duration::from_millis(10))
            .await
            .unwrap_err();
        assert_eq!(error.code, INTERNAL_ERROR);
        assert!(error.message.starts_with("Matara did not answer within"));
        assert!(matara.pending.lock().unwrap().is_empty());
    }
}
