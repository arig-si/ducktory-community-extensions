use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, HeaderName, Method, StatusCode, Uri},
};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, Response, redirect::Policy};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Service, State, elevenlabs::ElevenLabs, settings};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
pub(crate) const KEY: &str = "test-key";

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

/// A stand-in for ElevenLabs that answers each path as told, and with 404 any other.
#[derive(Clone, Default)]
pub(crate) struct StandIn {
    answers: Arc<Mutex<BTreeMap<String, Answer>>>,
    pub requests: Arc<Mutex<Vec<Received>>>,
}

type Answer = (StatusCode, HeaderMap, Vec<u8>);

#[derive(Clone)]
pub(crate) struct Received {
    pub method: Method,
    /// The path with its query.
    pub uri: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl StandIn {
    pub async fn start() -> (Self, ElevenLabs) {
        let stand_in = Self::default();
        stand_in.answer("/v1/user", StatusCode::OK, json!({}));
        let receiving = stand_in.clone();
        let router = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| async move {
                receiving.receive(Received {
                    method,
                    uri: uri.to_string(),
                    headers,
                    body: body.into(),
                })
            },
        );
        let api = format!("http://{}", serve(router).await);
        (stand_in, ElevenLabs::new(&api).unwrap())
    }

    fn receive(&self, request: Received) -> Answer {
        let answers = self.answers.lock().unwrap();
        // A page of voices is told apart by its whole address.
        let answer = answers
            .get(&request.uri)
            .or_else(|| answers.get(request.uri.split('?').next().unwrap()))
            .cloned();
        self.requests.lock().unwrap().push(request);
        answer.unwrap_or((StatusCode::NOT_FOUND, HeaderMap::new(), Vec::new()))
    }

    pub fn answer(&self, path: &str, status: StatusCode, answer: Value) {
        let answer = (status, HeaderMap::new(), answer.to_string().into_bytes());
        self.answers.lock().unwrap().insert(path.into(), answer);
    }

    pub fn answer_audio(&self, path: &str, headers: &[(&'static str, &str)], audio: &[u8]) {
        let headers = headers
            .iter()
            .map(|(name, value)| (HeaderName::from_static(name), value.parse().unwrap()))
            .collect();
        let answer = (StatusCode::OK, headers, audio.to_vec());
        self.answers.lock().unwrap().insert(path.into(), answer);
    }

    fn answer_key_check(&self, status: StatusCode, answer: Value) {
        self.answer("/v1/user", status, answer);
    }
}

/// ElevenLabs's real answer to a wrong key.
pub(crate) fn wrong_key() -> Value {
    json!({"detail": {
        "type": "authentication_error",
        "code": "unauthorized",
        "message": "Invalid API key",
        "status": "invalid_api_key",
        "request_id": "7df1faaf4bd4486ceceb0138969afe65",
    }})
}

pub(crate) fn may_not(permission: &str) -> Value {
    json!({"detail": {
        "status": "missing_permissions",
        "message": format!("The API key you used is missing the permission {permission} to execute this operation."),
    }})
}

async fn start(elevenlabs: ElevenLabs) -> (State, String) {
    let state = Arc::new(Service::new(EXTENSION_KEY.into(), elevenlabs));
    let address = serve(crate::router(state.clone(), settings::routes())).await;
    (state, address)
}

/// A connection as Matara makes it, and the Extension's answer to `initialize`.
async fn connect_to(address: &str) -> (Socket, Value) {
    let mut request = format!("ws://{address}/matara")
        .into_client_request()
        .unwrap();
    let bearer = format!("Bearer {EXTENSION_KEY}").parse().unwrap();
    request.headers_mut().insert("authorization", bearer);
    let (mut socket, _) = connect_async(request).await.unwrap();
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}});
    socket
        .send(Message::text(initialize.to_string()))
        .await
        .unwrap();
    let answer = socket.next().await.unwrap().unwrap().into_text().unwrap();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    (socket, answer["result"].clone())
}

pub(crate) async fn connect(elevenlabs: ElevenLabs) -> (Socket, Value) {
    connect_to(&start(elevenlabs).await.1).await
}

type Storage = Arc<Mutex<BTreeMap<String, Value>>>;

struct Extension {
    elevenlabs: StandIn,
    state: State,
    address: String,
    storage: Storage,
}

impl Extension {
    async fn connected_to_matara() -> Self {
        let (stand_in, elevenlabs) = StandIn::start().await;
        let (state, address) = start(elevenlabs).await;
        let (mut socket, _) = connect_to(&address).await;
        let storage = Storage::default();
        let kept = storage.clone();
        tokio::spawn(async move {
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let result = answer(&mut kept.lock().unwrap(), &request);
                let reply = json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
                socket.send(Message::text(reply.to_string())).await.unwrap();
            }
        });
        Self {
            elevenlabs: stand_in,
            state,
            address,
            storage,
        }
    }

    async fn get(&self, path: &str, role: &str) -> Response {
        let request = client().get(format!("http://{}{path}", self.address));
        send(request, role).await
    }

    async fn add_key(&self, key: &'static str, role: &str) -> Response {
        let request = client()
            .post(format!("http://{}/connect", self.address))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("key={key}"));
        send(request, role).await
    }

    async fn card(&self) -> String {
        self.get("/settings", "owner").await.text().await.unwrap()
    }

    fn stored(&self) -> Option<Value> {
        self.storage.lock().unwrap().get("api_key").cloned()
    }
}

fn client() -> Client {
    Client::builder().redirect(Policy::none()).build().unwrap()
}

async fn send(request: reqwest::RequestBuilder, role: &str) -> Response {
    request
        .bearer_auth(EXTENSION_KEY)
        .header("matara-user-role", role)
        .send()
        .await
        .unwrap()
}

fn answer(storage: &mut BTreeMap<String, Value>, request: &Value) -> Value {
    let params = &request["params"];
    let key = params["key"].as_str().unwrap();
    match request["method"].as_str().unwrap() {
        "storage/get" => storage.get(key).cloned().unwrap_or(Value::Null),
        "storage/set" => {
            let entry = json!({"value": params["value"], "secret": params["secret"]});
            storage.insert(key.into(), entry);
            json!({})
        }
        "storage/delete" => {
            storage.remove(key);
            json!({})
        }
        other => panic!("unexpected {other}"),
    }
}

#[tokio::test]
async fn it_introduces_itself_to_matara() {
    let (_, elevenlabs) = StandIn::start().await;
    let (_, answer) = connect(elevenlabs).await;
    assert_eq!(
        answer,
        json!({
            "protocolVersion": 1,
            "hooks": [],
            "title": "ElevenLabs",
            "mediaModels": true,
            "ui": {"settings": "/settings"},
        })
    );
}

#[tokio::test]
async fn only_matara_and_owners_reach_the_routes() {
    let extension = Extension::connected_to_matara().await;
    for path in ["/settings", "/connect", "/remove/secret"] {
        assert_eq!(extension.get(path, "admin").await.status(), 403);
        let without_key = reqwest::get(format!("http://{}{path}", extension.address));
        assert_eq!(without_key.await.unwrap().status(), 401);
    }
    assert_eq!(extension.add_key(KEY, "admin").await.status(), 403);
    assert_eq!(extension.stored(), None);
}

#[tokio::test]
async fn an_owner_adds_and_removes_a_key() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(
        extension.card().await,
        "<stack><text>Not connected</text><button-link href=\"/connect\">Add API key</button-link></stack>"
    );
    let page = extension.get("/connect", "owner").await;
    assert!(page.text().await.unwrap().contains("name=\"key\""));

    let answer = extension.add_key("+test-key%0A", "owner").await;
    assert_eq!(answer.status(), 303);
    assert_eq!(answer.headers()["location"], "/settings");
    let sent = extension.elevenlabs.requests.lock().unwrap()[0].clone();
    assert_eq!((sent.method, sent.uri.as_str()), (Method::GET, "/v1/user"));
    assert_eq!(sent.headers["xi-api-key"], KEY);
    assert_eq!(
        extension.stored().unwrap(),
        json!({"value": KEY, "secret": true})
    );
    let remove = format!("/remove/{}", extension.state.remove_secret);
    assert_eq!(
        extension.card().await,
        format!(
            "<stack><text>Connected</text><button-link href=\"{remove}\">Remove key</button-link></stack>"
        )
    );

    let forged = extension.get("/remove/forged", "owner").await;
    assert_eq!(forged.status(), 403);
    assert!(extension.stored().is_some());
    let answer = extension.get(&remove, "owner").await;
    assert_eq!(answer.headers()["location"], "/settings");
    assert_eq!(extension.stored(), None);
}

#[tokio::test]
async fn a_key_elevenlabs_does_not_confirm_is_not_stored_or_shown() {
    let extension = Extension::connected_to_matara().await;
    let refused = "ElevenLabs does not accept this API key.";
    for (status, answer, key, expected, message) in [
        (StatusCode::UNAUTHORIZED, wrong_key(), KEY, 422, refused),
        (StatusCode::OK, json!({}), "test%0Akey", 422, refused),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({}),
            KEY,
            502,
            "ElevenLabs did not complete the request. Try again later.",
        ),
    ] {
        extension.elevenlabs.answer_key_check(status, answer);
        let answer = extension.add_key(key, "owner").await;
        assert_eq!(answer.status(), expected);
        let page = answer.text().await.unwrap();
        assert!(page.contains(message), "{page}");
        assert!(page.contains("name=\"key\""), "{page}");
        assert!(!page.contains(KEY), "{page}");
        assert_eq!(extension.stored(), None);
    }
}

#[tokio::test]
async fn the_card_says_when_elevenlabs_no_longer_accepts_the_key() {
    let extension = Extension::connected_to_matara().await;
    extension.add_key(KEY, "owner").await;

    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    extension
        .elevenlabs
        .answer_key_check(unavailable, json!({}));
    assert!(extension.card().await.contains("<text>Connected</text>"));

    let status = StatusCode::UNAUTHORIZED;
    extension.elevenlabs.answer_key_check(status, wrong_key());
    let card = extension.card().await;
    assert!(
        card.contains("ElevenLabs no longer accepts the API key."),
        "{card}"
    );
    assert!(card.contains("Add API key"), "{card}");
    assert!(card.contains("Remove key"), "{card}");
}

#[tokio::test]
async fn a_key_that_may_not_read_the_user_is_accepted() {
    let extension = Extension::connected_to_matara().await;
    let status = StatusCode::UNAUTHORIZED;
    extension
        .elevenlabs
        .answer_key_check(status, may_not("user_read"));
    assert_eq!(extension.add_key(KEY, "owner").await.status(), 303);
    assert!(extension.card().await.contains("<text>Connected</text>"));
}
