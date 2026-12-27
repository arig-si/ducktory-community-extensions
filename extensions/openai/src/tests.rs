use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, Response, redirect::Policy};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Service, State, openai::OpenAi, settings};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
pub(crate) const KEY: &str = "sk-test-key";

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(crate) type Requests = Arc<Mutex<Vec<(HeaderMap, Value)>>>;

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

/// A stand-in for OpenAI that gives every request the same answer, until that is changed.
#[derive(Clone)]
pub(crate) struct StandIn {
    pub answer: Arc<Mutex<(StatusCode, Value)>>,
    pub requests: Requests,
}

impl StandIn {
    pub async fn start(status: StatusCode, answer: Value) -> (Self, OpenAi) {
        let stand_in = Self {
            answer: Arc::new(Mutex::new((status, answer))),
            requests: Requests::default(),
        };
        let (models, images, responses) = (stand_in.clone(), stand_in.clone(), stand_in.clone());
        let router = Router::new()
            .route(
                "/v1/models",
                get(move |headers: HeaderMap| async move { models.receive(headers, Value::Null) }),
            )
            .route(
                "/v1/images/generations",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        images.receive(headers, body)
                    },
                ),
            )
            .route(
                "/v1/responses",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        responses.receive(headers, body)
                    },
                ),
            );
        let api = format!("http://{}/v1", serve(router).await);
        (stand_in, OpenAi::new(&api).unwrap())
    }

    fn receive(&self, headers: HeaderMap, body: Value) -> (StatusCode, Json<Value>) {
        self.requests.lock().unwrap().push((headers, body));
        let (status, answer) = self.answer.lock().unwrap().clone();
        (status, Json(answer))
    }

    pub fn answer_with(&self, status: StatusCode, answer: Value) {
        *self.answer.lock().unwrap() = (status, answer);
    }
}

/// OpenAI's real answer to a wrong key.
fn wrong_key() -> Value {
    json!({"error": {
        "message": "Incorrect API key provided: sk-test-key. You can find your API key at https://platform.openai.com/account/api-keys.",
        "type": "invalid_request_error",
        "param": null,
        "code": "invalid_api_key",
    }})
}

async fn start(openai: OpenAi) -> (State, String) {
    let state = Arc::new(Service::new(EXTENSION_KEY.into(), openai));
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

pub(crate) async fn connect(openai: OpenAi) -> (Socket, Value) {
    connect_to(&start(openai).await.1).await
}

type Storage = Arc<Mutex<BTreeMap<String, Value>>>;

struct Extension {
    openai: StandIn,
    state: State,
    address: String,
    storage: Storage,
}

impl Extension {
    async fn connected_to_matara() -> Self {
        let (stand_in, openai) = StandIn::start(StatusCode::OK, json!({"data": []})).await;
        let (state, address) = start(openai).await;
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
            openai: stand_in,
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
    let (_, openai) = StandIn::start(StatusCode::OK, json!({})).await;
    let (_, answer) = connect(openai).await;
    assert_eq!(
        answer,
        json!({
            "protocolVersion": 1,
            "hooks": [],
            "title": "OpenAI",
            "mediaModels": true,
            "webProviders": true,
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

    let answer = extension.add_key("+sk-test-key%0A", "owner").await;
    assert_eq!(answer.status(), 303);
    assert_eq!(answer.headers()["location"], "/settings");
    let bearer = extension.openai.requests.lock().unwrap()[0].0["authorization"].clone();
    assert_eq!(bearer, format!("Bearer {KEY}"));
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
async fn a_key_openai_does_not_confirm_is_not_stored_or_shown() {
    let extension = Extension::connected_to_matara().await;
    let refused = "OpenAI does not accept this API key.";
    for (status, answer, key, expected, message) in [
        (StatusCode::UNAUTHORIZED, wrong_key(), KEY, 422, refused),
        (StatusCode::OK, json!({}), "sk%0Atest", 422, refused),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({}),
            KEY,
            502,
            "OpenAI did not complete the request. Try again later.",
        ),
    ] {
        extension.openai.answer_with(status, answer);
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
async fn the_card_says_when_openai_no_longer_accepts_the_key() {
    let extension = Extension::connected_to_matara().await;
    extension.add_key(KEY, "owner").await;

    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    extension.openai.answer_with(unavailable, json!({}));
    assert!(extension.card().await.contains("<text>Connected</text>"));

    let status = StatusCode::UNAUTHORIZED;
    extension.openai.answer_with(status, wrong_key());
    let card = extension.card().await;
    assert!(
        card.contains("OpenAI no longer accepts the API key."),
        "{card}"
    );
    assert!(card.contains("Add API key"), "{card}");
    assert!(card.contains("Remove key"), "{card}");
}

#[tokio::test]
async fn an_image_is_openais_answer_unchanged() {
    let answer =
        json!({"created": 1, "data": [{"b64_json": "aW1hZ2U="}], "usage": {"total_tokens": 7}});
    let (stand_in, openai) = StandIn::start(StatusCode::OK, answer.clone()).await;
    let request = json!({"model": "an-image-model", "prompt": "A duck"});
    assert_eq!(openai.generate_image(KEY, &request).await.unwrap(), answer);
    let (headers, body) = stand_in.requests.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    assert_eq!(body, request);
}

#[tokio::test]
async fn a_refused_image_gives_openais_reason_but_never_the_key() {
    let reason = json!({"error": {"code": "billing_hard_limit_reached", "message": "Billing hard limit has been reached."}});
    let (stand_in, openai) = StandIn::start(StatusCode::BAD_REQUEST, reason).await;
    let failure = openai.generate_image(KEY, &json!({})).await.unwrap_err();
    assert_eq!(
        failure.1,
        "OpenAI generated no image: Billing hard limit has been reached."
    );
    assert_eq!(stand_in.requests.lock().unwrap().len(), 1);

    stand_in.answer_with(StatusCode::UNAUTHORIZED, wrong_key());
    let failure = openai.generate_image(KEY, &json!({})).await.unwrap_err();
    assert_eq!(failure.1, "OpenAI generated no image: invalid_api_key");
}
