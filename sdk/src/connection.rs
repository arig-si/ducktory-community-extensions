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

use crate::decision::{Decide, DecisionProvider, DecisionProviders, Decisions};
use crate::media::{
    GeneratedMedia, MediaKind, MediaModel, MediaModelDetails, MediaModelPage, MediaModelSearch,
    MediaRequest, best_first,
};
use crate::tool::{Tool, ToolCall, ToolResult, Tools};
use crate::web::{WebFetch, WebPage, WebProvider, WebProviders, WebSearch, WebSearchResults};

const PROTOCOL_VERSION: i64 = 1;
const MAX_MESSAGE_BYTES: usize = 8_000_000;
const SILENCE_LIMIT: Duration = Duration::from_secs(90);
const STORAGE_TIMEOUT: Duration = Duration::from_secs(10);
const WORK_ITEM_TIMEOUT: Duration = Duration::from_secs(10);
const TIMER_TIMEOUT: Duration = Duration::from_secs(30);
/// Longer than Matara waits for the Workbench's provider.
const FILE_TIMEOUT: Duration = Duration::from_secs(4 * 60);
/// Base64 characters in one message to Matara, which takes 8 MB. A multiple of 4, so each part
/// decodes on its own.
const DATA_PART: usize = 6_000_000;
/// Bytes of a file in one answer from a Workbench, whose output keeps its last 1,000,000 bytes.
/// A multiple of 3, so the base64 of the parts joins into the base64 of the file.
const READ_PART: u64 = 720_000;
const EXEC_TIMEOUT: Duration = Duration::from_secs(60);
const ANSWER_MARGIN: Duration = Duration::from_secs(10);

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

    fn method_not_found() -> Self {
        Self {
            code: METHOD_NOT_FOUND,
            message: "Method not found".into(),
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

    /// The `initialize` result without `protocolVersion`. An Extension that offers media models
    /// says `"mediaModels": true` and implements the three functions for them below. One that offers
    /// web providers says `"webProviders": true` and implements [`Extension::list_web_providers`]
    /// with [`Extension::search_web`], [`Extension::fetch_web_page`] or both. One that offers
    /// decision providers says `"decisionProviders": true` and implements
    /// [`Extension::list_decision_providers`] and [`Extension::decide`]. One that brings tools of
    /// its own says `"tools": true` and implements [`Extension::list_tools`] and
    /// [`Extension::call_tool`].
    fn initialize(&self) -> Value;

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
        async { Err(RpcError::method_not_found()) }
    }

    /// The media models of that kind, or all of them, the best first.
    fn list_media_models(
        self: Arc<Self>,
        matara: Arc<Matara>,
        kind: Option<MediaKind>,
    ) -> impl Future<Output = Result<Vec<MediaModel>, RpcError>> + Send {
        let _ = (matara, kind);
        async { Err(RpcError::method_not_found()) }
    }

    /// Answers `mediaModel/list` from [`Extension::list_media_models`]. An Extension with many
    /// models implements this one instead, with pages and its provider's own search.
    fn search_media_models(
        self: Arc<Self>,
        matara: Arc<Matara>,
        search: MediaModelSearch,
    ) -> impl Future<Output = Result<MediaModelPage, RpcError>> + Send {
        async move {
            let models = self.list_media_models(matara, search.kind).await?;
            Ok(MediaModelPage {
                models: match search.query {
                    Some(query) => best_first(models, &query),
                    None => models,
                },
                next_cursor: None,
            })
        }
    }

    fn get_media_model(
        self: Arc<Self>,
        matara: Arc<Matara>,
        name: String,
    ) -> impl Future<Output = Result<MediaModelDetails, RpcError>> + Send {
        let _ = (matara, name);
        async { Err(RpcError::method_not_found()) }
    }

    /// Generates, puts the files in the Workbench, with [`Matara::write_file`] or
    /// [`Matara::write_data`], and answers.
    /// Called only with input that fits the `input_schema` of [`Extension::get_media_model`].
    fn generate_media(
        self: Arc<Self>,
        matara: Arc<Matara>,
        request: MediaRequest,
    ) -> impl Future<Output = Result<GeneratedMedia, RpcError>> + Send {
        let _ = (matara, request);
        async { Err(RpcError::method_not_found()) }
    }

    /// The web providers that can be used now. Another Extension may offer one of the same name.
    fn list_web_providers(
        self: Arc<Self>,
        matara: Arc<Matara>,
    ) -> impl Future<Output = Result<Vec<WebProvider>, RpcError>> + Send {
        let _ = matara;
        async { Err(RpcError::method_not_found()) }
    }

    /// Answers `web/search`. The agent reads the message of an error word for word.
    fn search_web(
        self: Arc<Self>,
        matara: Arc<Matara>,
        search: WebSearch,
    ) -> impl Future<Output = Result<WebSearchResults, RpcError>> + Send {
        let _ = (matara, search);
        async { Err(RpcError::method_not_found()) }
    }

    /// Answers `web/fetch` with the page's text, or with the path of a file it wrote the text
    /// into with [`Matara::write_data`]. The agent reads the message of an error word for word.
    fn fetch_web_page(
        self: Arc<Self>,
        matara: Arc<Matara>,
        fetch: WebFetch,
    ) -> impl Future<Output = Result<WebPage, RpcError>> + Send {
        let _ = (matara, fetch);
        async { Err(RpcError::method_not_found()) }
    }

    /// The decision providers that can be used now. Another Extension may offer one of the same
    /// name.
    fn list_decision_providers(
        self: Arc<Self>,
        matara: Arc<Matara>,
    ) -> impl Future<Output = Result<Vec<DecisionProvider>, RpcError>> + Send {
        let _ = matara;
        async { Err(RpcError::method_not_found()) }
    }

    /// Answers `decision/decide` with one answer for each question, under the question's id. The
    /// agent reads the message of an error word for word.
    fn decide(
        self: Arc<Self>,
        matara: Arc<Matara>,
        decide: Decide,
    ) -> impl Future<Output = Result<Decisions, RpcError>> + Send {
        let _ = (matara, decide);
        async { Err(RpcError::method_not_found()) }
    }

    /// The Extension's own tools that agents can call now. An agent is offered a tool only while
    /// it is listed here.
    fn list_tools(
        self: Arc<Self>,
        matara: Arc<Matara>,
    ) -> impl Future<Output = Result<Vec<Tool>, RpcError>> + Send {
        let _ = matara;
        async { Err(RpcError::method_not_found()) }
    }

    /// Answers `tool/call` with any JSON, which the agent reads as it is. The agent reads the
    /// message of an error word for word.
    fn call_tool(
        self: Arc<Self>,
        matara: Arc<Matara>,
        call: ToolCall,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = (matara, call);
        async { Err(RpcError::method_not_found()) }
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

    /// Writes `data`, a file in base64, into `path` through commands in the Workbench, which need
    /// `sh` and `base64` there. For a file that has no URL for [`Matara::write_file`].
    pub async fn write_data(
        &self,
        workbench_id: &str,
        path: &str,
        data: &str,
    ) -> Result<(), RpcError> {
        let failed = "Could not write the file into the Workbench";
        let mut script = r#"mkdir -p -- "$(dirname -- "$1")" && base64 -d > "$1.part""#;
        let mut rest = data;
        while !rest.is_empty() {
            let (part, after) = rest
                .split_at_checked(DATA_PART.min(rest.len()))
                .ok_or_else(|| RpcError::internal("The file's data is not base64."))?;
            self.run(workbench_id, script, &[path], part, failed)
                .await?;
            script = r#"base64 -d >> "$1.part""#;
            rest = after;
        }
        self.run(
            workbench_id,
            r#"mv -f -- "$1.part" "$1""#,
            &[path],
            "",
            failed,
        )
        .await?;
        Ok(())
    }

    /// Reads the file at `path` through commands in the Workbench, which need `sh` and `base64`
    /// there, and gives it in base64. A file of more than `limit` bytes is refused unread.
    pub async fn read_data(
        &self,
        workbench_id: &str,
        path: &str,
        limit: u64,
    ) -> Result<String, RpcError> {
        let failed = "Could not read the file in the Workbench";
        let size = self
            .run(workbench_id, r#"wc -c < "$1""#, &[path], "", failed)
            .await?;
        let size: u64 = size
            .trim()
            .parse()
            .map_err(|_| RpcError::internal(format!("{failed}: its size is unreadable")))?;
        if size > limit {
            return Err(RpcError::invalid_params(format!(
                "{path} is {size} bytes, and at most {limit} can be read."
            )));
        }
        let script = r#"tail -c "+$2" -- "$1" | head -c "$3" | base64 | tr -d '\n'"#;
        let mut data = String::new();
        for start in (1..=size).step_by(READ_PART as usize) {
            let arguments = [path, &start.to_string(), &READ_PART.to_string()];
            data += &self
                .run(workbench_id, script, &arguments, "", failed)
                .await?;
        }
        Ok(data)
    }

    /// Runs `script` with `sh` in the Workbench and gives what it wrote to its output.
    async fn run(
        &self,
        workbench_id: &str,
        script: &str,
        arguments: &[&str],
        stdin: &str,
        failed: &str,
    ) -> Result<String, RpcError> {
        let mut command = vec!["sh", "-c", script, "sh"];
        command.extend(arguments);
        let params = json!({
            "workbenchId": workbench_id,
            "command": command,
            "stdin": stdin,
            "timeoutMs": EXEC_TIMEOUT.as_millis() as u64,
        });
        let answer = self
            .request("workbench/exec", params, EXEC_TIMEOUT + ANSWER_MARGIN)
            .await
            .map_err(|error| RpcError {
                code: error.code,
                message: format!("{failed}: {}", error.message),
            })?;
        if answer["exitCode"] != 0 {
            let stderr = answer["stderr"].as_str().unwrap_or_default().trim();
            return Err(RpcError::internal(format!("{failed}: {stderr}")));
        }
        if answer["truncated"] == true {
            return Err(RpcError::internal(format!(
                "{failed}: the Workbench cut the command's output"
            )));
        }
        Ok(answer["stdout"].as_str().unwrap_or_default().to_owned())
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
            "workbench/prepare"
            | "inference/get"
            | "timer/fired"
            | "mediaModel/list"
            | "mediaModel/get"
            | "media/generate"
            | "webProvider/list"
            | "web/search"
            | "web/fetch"
            | "decisionProvider/list"
            | "decision/decide"
            | "tool/list"
            | "tool/call"
                if initialized =>
            {
                let (extension, matara) = (extension.clone(), matara.clone());
                handlers.spawn(async move {
                    let reply = match method.as_str() {
                        "timer/fired" => extension.timer_fired(matara.clone(), params).await,
                        "inference/get" => extension.get_inference(matara.clone(), params).await,
                        "mediaModel/list" => list(extension, matara.clone(), params).await,
                        "mediaModel/get" => get_model(extension, matara.clone(), params).await,
                        "media/generate" => generate(extension, matara.clone(), params).await,
                        "webProvider/list" => list_providers(extension, matara.clone()).await,
                        "web/search" => search(extension, matara.clone(), params).await,
                        "web/fetch" => fetch(extension, matara.clone(), params).await,
                        "decisionProvider/list" => {
                            list_decision_providers(extension, matara.clone()).await
                        }
                        "decision/decide" => decide(extension, matara.clone(), params).await,
                        "tool/list" => list_tools(extension, matara.clone()).await,
                        "tool/call" => call_tool(extension, matara.clone(), params).await,
                        _ => extension.prepare(matara.clone(), params).await,
                    };
                    matara.respond(&id, reply);
                });
            }
            "workbench/prepare"
            | "inference/get"
            | "timer/fired"
            | "mediaModel/list"
            | "mediaModel/get"
            | "media/generate"
            | "webProvider/list"
            | "web/search"
            | "web/fetch"
            | "decisionProvider/list"
            | "decision/decide"
            | "tool/list"
            | "tool/call" => matara.refuse(&id, INVALID_REQUEST, "Invalid Request"),
            _ => matara.refuse(&id, METHOD_NOT_FOUND, "Method not found"),
        }
    }

    handlers.shutdown().await;
    drop(matara);
    let _ = writer.await;
    tracing::info!("Matara disconnected");
}

#[derive(Deserialize)]
struct GetMediaModel {
    model: String,
}

async fn list<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let search = read("mediaModel/list", params)?;
    Ok(json!(extension.search_media_models(matara, search).await?))
}

async fn get_model<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let GetMediaModel { model } = read("mediaModel/get", params)?;
    Ok(json!(extension.get_media_model(matara, model).await?))
}

async fn generate<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let mut request: MediaRequest = read("media/generate", params)?;
    request.folder = request.folder.trim_end_matches('/').into();
    let model = extension
        .clone()
        .get_media_model(matara.clone(), request.model.clone())
        .await?;
    model.check(&request.input)?;
    Ok(json!(extension.generate_media(matara, request).await?))
}

async fn list_providers<E: Extension>(extension: Arc<E>, matara: Arc<Matara>) -> Reply {
    let providers = extension.list_web_providers(matara).await?;
    Ok(json!(WebProviders { providers }))
}

async fn search<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let search = read("web/search", params)?;
    Ok(json!(extension.search_web(matara, search).await?))
}

async fn fetch<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let fetch = read("web/fetch", params)?;
    Ok(json!(extension.fetch_web_page(matara, fetch).await?))
}

async fn list_decision_providers<E: Extension>(extension: Arc<E>, matara: Arc<Matara>) -> Reply {
    let providers = extension.list_decision_providers(matara).await?;
    Ok(json!(DecisionProviders { providers }))
}

async fn decide<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let decide = read("decision/decide", params)?;
    Ok(json!(extension.decide(matara, decide).await?))
}

async fn list_tools<E: Extension>(extension: Arc<E>, matara: Arc<Matara>) -> Reply {
    let tools = extension.list_tools(matara).await?;
    Ok(json!(Tools { tools }))
}

async fn call_tool<E: Extension>(extension: Arc<E>, matara: Arc<Matara>, params: Value) -> Reply {
    let call = read("tool/call", params)?;
    let result = extension.call_tool(matara, call).await?;
    Ok(json!(ToolResult { result }))
}

fn read<T: DeserializeOwned>(method: &str, params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params)
        .map_err(|_| RpcError::invalid_params(format!("Matara sent an unreadable {method}.")))
}

#[cfg(test)]
mod tests {
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, connect_async,
        tungstenite::{Message as Frame, client::IntoClientRequest},
    };

    use std::collections::BTreeMap;

    use serde_json::Map;

    use super::*;
    use crate::decision::{Answer, QuestionKind};
    use crate::media::MediaFile;
    use crate::web::{WebPageContent, WebSearchResult};

    struct Painter(Connection);

    impl Extension for Painter {
        fn connection(&self) -> &Connection {
            &self.0
        }

        fn initialize(&self) -> Value {
            json!({"hooks": [], "mediaModels": true, "webProviders": true, "decisionProviders": true, "tools": true})
        }

        async fn list_media_models(
            self: Arc<Self>,
            _matara: Arc<Matara>,
            kind: Option<MediaKind>,
        ) -> Result<Vec<MediaModel>, RpcError> {
            let models = [
                ("painter-1", MediaKind::Image),
                ("statue-1", MediaKind::ThreeD),
            ];
            Ok(models
                .into_iter()
                .filter(|(_, makes)| kind.is_none_or(|kind| kind == *makes))
                .map(|(name, kind)| MediaModel {
                    name: name.into(),
                    kind,
                    description: "For tests.".into(),
                })
                .collect())
        }

        async fn get_media_model(
            self: Arc<Self>,
            _matara: Arc<Matara>,
            name: String,
        ) -> Result<MediaModelDetails, RpcError> {
            Ok(MediaModelDetails {
                input_schema: json!({
                    "type": "object",
                    "title": name,
                    "additionalProperties": false,
                    "properties": {
                        "seed": {"type": "integer"},
                        "shots": {"items": {"properties": {"size": {"enum": ["1K", "2K"]}}}},
                    },
                }),
                returns: "One PNG.".into(),
            })
        }

        async fn generate_media(
            self: Arc<Self>,
            matara: Arc<Matara>,
            request: MediaRequest,
        ) -> Result<GeneratedMedia, RpcError> {
            let path = format!("{}/cat.png", request.folder);
            matara
                .write_file(&request.workbench_id, &path, "https://files.example/cat")
                .await?;
            Ok(GeneratedMedia {
                files: vec![MediaFile {
                    path,
                    media_type: "image/png".into(),
                }],
                data: Map::from_iter([("seed".into(), request.input["seed"].clone())]),
            })
        }

        async fn list_web_providers(
            self: Arc<Self>,
            _matara: Arc<Matara>,
        ) -> Result<Vec<WebProvider>, RpcError> {
            Ok(vec![WebProvider {
                name: "gallery".into(),
                search: true,
                fetch: true,
            }])
        }

        async fn search_web(
            self: Arc<Self>,
            _matara: Arc<Matara>,
            search: WebSearch,
        ) -> Result<WebSearchResults, RpcError> {
            if search.query.is_empty() {
                return Err(RpcError::invalid_params("Say what to look for."));
            }
            Ok(WebSearchResults {
                results: (1..=search.limit)
                    .map(|number| WebSearchResult {
                        title: format!("{} {number}", search.query),
                        url: format!("https://gallery.example/{number}"),
                        snippet: format!("Found by {}.", search.provider),
                    })
                    .collect(),
                answer: search.query.ends_with('?').then(|| "Yes.".into()),
            })
        }

        async fn fetch_web_page(
            self: Arc<Self>,
            matara: Arc<Matara>,
            fetch: WebFetch,
        ) -> Result<WebPage, RpcError> {
            let content = if fetch.url.ends_with("/long") {
                let path = "pages/long.md";
                matara
                    .write_data(&fetch.workbench_id, path, "TG9uZy4=")
                    .await?;
                WebPageContent::Path(path.into())
            } else {
                WebPageContent::Text("Short.".into())
            };
            Ok(WebPage {
                title: "Cats".into(),
                content,
            })
        }

        async fn list_decision_providers(
            self: Arc<Self>,
            _matara: Arc<Matara>,
        ) -> Result<Vec<DecisionProvider>, RpcError> {
            Ok(vec![DecisionProvider {
                name: "critic".into(),
                images: true,
                video: false,
            }])
        }

        async fn decide(
            self: Arc<Self>,
            matara: Arc<Matara>,
            decide: Decide,
        ) -> Result<Decisions, RpcError> {
            let mut answers = BTreeMap::new();
            for (id, question) in decide.questions {
                let mut seen = String::new();
                for path in decide.files.iter().chain(&question.files) {
                    seen += &matara
                        .read_data(&decide.workbench_id, path, 2_000_000)
                        .await?;
                }
                let answer = match question.kind {
                    QuestionKind::Noul if seen.is_empty() => Answer::Refused {
                        refused: format!("{} names no picture.", question.instructions),
                    },
                    QuestionKind::Noul => Answer::Noul { noul: 0.93 },
                    QuestionKind::Choice { criteria } => Answer::Choice {
                        choice: criteria.keys().next().cloned().unwrap_or_default(),
                        confidence: 0.88,
                        probabilities: criteria.into_keys().map(|option| (option, 0.5)).collect(),
                    },
                    QuestionKind::Score { criteria } => Answer::Score {
                        score: criteria.last().cloned().unwrap_or_default(),
                        confidence: 0.71,
                        probabilities: criteria.into_iter().map(|level| (level, 0.5)).collect(),
                    },
                };
                answers.insert(id, answer);
            }
            Ok(Decisions { answers })
        }

        async fn list_tools(self: Arc<Self>, _matara: Arc<Matara>) -> Result<Vec<Tool>, RpcError> {
            Ok(vec![Tool {
                name: "frame".into(),
                description: "Frames a picture.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"picture": {"type": "string"}},
                    "required": ["picture"],
                }),
            }])
        }

        async fn call_tool(
            self: Arc<Self>,
            _matara: Arc<Matara>,
            call: ToolCall,
        ) -> Result<Value, RpcError> {
            match call.arguments["picture"].as_str() {
                Some(picture) => Ok(json!({
                    "framed": picture, "by": call.name, "in": call.workbench_id,
                })),
                None => Err(RpcError::invalid_params("Say which picture to frame.")),
            }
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

    async fn connected() -> Socket {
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
        socket.receive().await;
        socket
    }

    async fn asked(method: &str, params: Value) -> (Socket, Value) {
        let mut socket = connected().await;
        socket
            .send(json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}))
            .await;
        let message = socket.receive().await;
        (socket, message)
    }

    async fn asked_to_generate(folder: &str) -> (Socket, Value) {
        let params = json!({
            "workbenchId": "wb_1", "model": "painter-1", "input": {"seed": 7}, "folder": folder,
        });
        asked("media/generate", params).await
    }

    #[tokio::test]
    async fn the_media_models_of_a_kind_are_listed() {
        let (_socket, answer) = asked("mediaModel/list", json!({"kind": "3d"})).await;
        assert_eq!(
            answer["result"],
            json!({"models": [{"name": "statue-1", "kind": "3d", "description": "For tests."}]})
        );
        let (_socket, answer) = asked("mediaModel/list", json!({})).await;
        assert_eq!(answer["result"]["models"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_query_orders_the_media_models_and_drops_none() {
        let found = async |query: &str| {
            let (_socket, answer) = asked("mediaModel/list", json!({"query": query})).await;
            let models = answer["result"]["models"].as_array().unwrap().clone();
            models
                .iter()
                .map(|model| model["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(found("Statue tests").await, ["statue-1", "painter-1"]);
        assert_eq!(found("cheapest").await, ["painter-1", "statue-1"]);
    }

    #[tokio::test]
    async fn a_media_model_says_what_it_takes_and_returns() {
        let (_socket, answer) = asked("mediaModel/get", json!({"model": "painter-1"})).await;
        assert_eq!(answer["result"]["inputSchema"]["title"], json!("painter-1"));
        assert_eq!(answer["result"]["returns"], "One PNG.");
    }

    #[tokio::test]
    async fn generated_media_is_answered_once_its_file_is_written() {
        let (mut socket, file_write) = asked_to_generate("media/a").await;
        assert_eq!(file_write["method"], "file/write");
        assert_eq!(
            file_write["params"],
            json!({"workbenchId": "wb_1", "path": "media/a/cat.png", "from": "https://files.example/cat"})
        );
        socket
            .send(json!({"jsonrpc": "2.0", "id": file_write["id"], "result": {}}))
            .await;
        assert_eq!(
            socket.receive().await["result"],
            json!({
                "files": [{"path": "media/a/cat.png", "mediaType": "image/png"}],
                "data": {"seed": 7},
            })
        );
    }

    #[tokio::test]
    async fn a_slash_at_the_end_of_the_folder_is_not_doubled() {
        let (_socket, file_write) = asked_to_generate("media/a/").await;
        assert_eq!(file_write["params"]["path"], "media/a/cat.png");
    }

    #[tokio::test]
    async fn input_that_does_not_fit_the_schema_is_refused_by_field() {
        let input = json!({"sed": 7, "seed": "x", "shots": [{"size": "8K"}]});
        let params = json!({
            "workbenchId": "wb_1", "model": "painter-1", "input": input, "folder": "media/a",
        });
        let (_socket, answer) = asked("media/generate", params).await;
        assert_eq!(answer["error"]["code"], INVALID_PARAMS);
        let message = answer["error"]["message"].as_str().unwrap();
        println!("{message}");
        assert!(message.contains("'sed' was unexpected"));
        assert!(message.contains("input/seed: value is not of type \"integer\""));
        assert!(message.contains("input/shots/0/size: value is not one of \"1K\" or \"2K\""));
    }

    #[tokio::test]
    async fn a_failed_transfer_answers_with_its_reason() {
        let (mut socket, file_write) = asked_to_generate("media/a").await;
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
    async fn the_web_providers_are_listed() {
        let (_socket, answer) = asked("webProvider/list", json!({})).await;
        assert_eq!(
            answer["result"],
            json!({"providers": [{"name": "gallery", "search": true, "fetch": true}]})
        );
    }

    #[tokio::test]
    async fn a_web_search_gives_results_and_an_answer_when_there_is_one() {
        let search = async |query: &str| {
            let params = json!({"query": query, "limit": 1, "provider": "gallery"});
            asked("web/search", params).await.1
        };
        assert_eq!(
            search("cats").await["result"],
            json!({"results": [{
                "title": "cats 1", "url": "https://gallery.example/1", "snippet": "Found by gallery.",
            }]})
        );
        assert_eq!(search("cats?").await["result"]["answer"], "Yes.");
        assert_eq!(
            search("").await["error"],
            json!({"code": INVALID_PARAMS, "message": "Say what to look for."})
        );
    }

    #[tokio::test]
    async fn a_web_page_is_its_text_or_the_path_of_its_file() {
        let fetch = async |url: &str| {
            let params = json!({"workbenchId": "wb_1", "url": url, "provider": "gallery"});
            asked("web/fetch", params).await
        };
        let (_socket, answer) = fetch("https://gallery.example/short").await;
        assert_eq!(answer["result"], json!({"title": "Cats", "text": "Short."}));

        let (mut socket, mut message) = fetch("https://gallery.example/long").await;
        while message["method"] == "workbench/exec" {
            assert_eq!(message["params"]["workbenchId"], "wb_1");
            socket
                .send(json!({"jsonrpc": "2.0", "id": message["id"], "result": {
                    "exitCode": 0, "stdout": "", "stderr": "", "truncated": false,
                }}))
                .await;
            message = socket.receive().await;
        }
        assert_eq!(
            message["result"],
            json!({"title": "Cats", "path": "pages/long.md"})
        );
    }

    #[tokio::test]
    async fn the_decision_providers_are_listed() {
        let (_socket, answer) = asked("decisionProvider/list", json!({})).await;
        assert_eq!(
            answer["result"],
            json!({"providers": [{"name": "critic", "images": true, "video": false}]})
        );
    }

    #[tokio::test]
    async fn each_question_is_answered_under_its_id() {
        let params = json!({
            "workbenchId": "wb_1",
            "state": "A support message.",
            "questions": {
                "pictured": {"type": "noul", "instructions": "Is the product in the picture?"},
                "department": {"type": "choice", "instructions": "Who should handle it?",
                    "criteria": {"billing": "money matters", "support": "product problems"}},
                "anger": {"type": "score", "instructions": "How angry is the customer?",
                    "criteria": ["calm", "annoyed", "furious"]},
            },
            "provider": "critic",
        });
        let (_socket, answer) = asked("decision/decide", params).await;
        assert_eq!(
            answer["result"],
            json!({"answers": {
                "pictured": {"refused": "Is the product in the picture? names no picture."},
                "department": {"choice": "billing", "confidence": 0.88,
                    "probabilities": {"billing": 0.5, "support": 0.5}},
                "anger": {"score": "furious", "confidence": 0.71,
                    "probabilities": {"calm": 0.5, "annoyed": 0.5, "furious": 0.5}},
            }})
        );
    }

    #[tokio::test]
    async fn a_question_without_what_its_type_needs_is_unreadable() {
        let params = json!({
            "workbenchId": "wb_1", "state": "", "provider": "critic",
            "questions": {"department": {"type": "choice", "instructions": "Who?"}},
        });
        let (_socket, answer) = asked("decision/decide", params).await;
        assert_eq!(
            answer["error"],
            json!({"code": INVALID_PARAMS, "message": "Matara sent an unreadable decision/decide."})
        );
    }

    /// Asks one yes or no question about `files` and answers `workbench/exec` as a Workbench
    /// holding `file` would, until the Extension answers. Gives the answer and the commands run.
    async fn decided_about(files: Value, file: &[u8]) -> (Value, Vec<Value>) {
        let params = json!({
            "workbenchId": "wb_1", "state": "Reference product photo.", "files": files,
            "questions": {"a_matches": {"type": "noul", "instructions": "The same product?",
                "files": ["candidates/a.jpg"]}},
            "provider": "critic",
        });
        let (mut socket, mut message) = asked("decision/decide", params).await;
        let mut commands = vec![];
        while message["method"] == "workbench/exec" {
            let command = message["params"]["command"].clone();
            let stdout = match command[5].as_str() {
                None => format!(" {}\n", file.len()),
                Some(start) => {
                    let start = start.parse::<usize>().unwrap() - 1;
                    let end = file.len().min(start + READ_PART as usize);
                    String::from_utf8(file[start..end].to_vec()).unwrap()
                }
            };
            commands.push(command);
            socket
                .send(json!({"jsonrpc": "2.0", "id": message["id"], "result": {
                    "exitCode": 0, "stdout": stdout, "stderr": "", "truncated": false,
                }}))
                .await;
            message = socket.receive().await;
        }
        (message, commands)
    }

    #[tokio::test]
    async fn a_file_is_read_from_the_workbench_in_parts() {
        let file = vec![b'A'; READ_PART as usize + 4];
        let (answer, commands) = decided_about(json!(["inputs/reference.jpg"]), &file).await;
        assert_eq!(
            answer["result"],
            json!({"answers": {"a_matches": {"noul": 0.93}}})
        );
        let read: Vec<_> = commands
            .iter()
            .map(|command| {
                let arguments = command.as_array().unwrap()[4..].to_vec();
                Value::Array(arguments)
            })
            .collect();
        assert_eq!(
            read,
            [
                json!(["inputs/reference.jpg"]),
                json!(["inputs/reference.jpg", "1", "720000"]),
                json!(["inputs/reference.jpg", "720001", "720000"]),
                json!(["candidates/a.jpg"]),
                json!(["candidates/a.jpg", "1", "720000"]),
                json!(["candidates/a.jpg", "720001", "720000"]),
            ]
        );
    }

    #[tokio::test]
    async fn a_file_over_the_limit_is_refused_unread() {
        let (answer, commands) = decided_about(json!([]), &vec![b'A'; 2_000_001]).await;
        assert_eq!(
            answer["error"],
            json!({"code": INVALID_PARAMS,
                "message": "candidates/a.jpg is 2000001 bytes, and at most 2000000 can be read."})
        );
        assert_eq!(commands.len(), 1);
    }

    #[tokio::test]
    async fn the_tools_are_listed() {
        let (_socket, answer) = asked("tool/list", json!({})).await;
        assert_eq!(
            answer["result"],
            json!({"tools": [{
                "name": "frame",
                "description": "Frames a picture.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"picture": {"type": "string"}},
                    "required": ["picture"],
                },
            }]})
        );
    }

    #[tokio::test]
    async fn a_tool_call_answers_with_the_tools_result_or_its_error() {
        let call = async |arguments: Value| {
            let params = json!({"workbenchId": "wb_1", "name": "frame", "arguments": arguments});
            asked("tool/call", params).await.1
        };
        assert_eq!(
            call(json!({"picture": "cat.png"})).await["result"],
            json!({"result": {"framed": "cat.png", "by": "frame", "in": "wb_1"}})
        );
        assert_eq!(
            call(json!({})).await["error"],
            json!({"code": INVALID_PARAMS, "message": "Say which picture to frame."})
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
