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

use crate::{Service, State, jev::Jev, settings};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
pub(crate) const KEY: &str = "ts-test-key";

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(crate) type Requests = Arc<Mutex<Vec<(HeaderMap, Value)>>>;

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

#[derive(Clone)]
pub(crate) struct StandIn {
    pub answer: Arc<Mutex<(StatusCode, Value)>>,
    pub requests: Requests,
}

impl StandIn {
    pub async fn start(status: StatusCode, answer: Value) -> (Self, Jev) {
        let stand_in = Self {
            answer: Arc::new(Mutex::new((status, answer))),
            requests: Requests::default(),
        };
        let (models, questions) = (stand_in.clone(), stand_in.clone());
        let router = Router::new()
            .route(
                "/v1/models",
                get(move |headers: HeaderMap| async move { models.receive(headers, Value::Null) }),
            )
            .route(
                "/v1/systemone",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        questions.receive(headers, body)
                    },
                ),
            );
        let api = format!("http://{}/v1", serve(router).await);
        (stand_in, Jev::new(&api).unwrap())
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

fn wrong_key() -> Value {
    json!({"detail": {
        "error_type": "authentication_error",
        "message": "Must supply an API key! Check your request and try again.",
    }})
}

async fn start(jev: Jev) -> (State, String) {
    let state = Arc::new(Service::new(EXTENSION_KEY.into(), jev));
    let address = serve(crate::router(state.clone(), settings::routes())).await;
    (state, address)
}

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

pub(crate) async fn connect(jev: Jev) -> (Socket, Value) {
    connect_to(&start(jev).await.1).await
}

type Storage = Arc<Mutex<BTreeMap<String, Value>>>;

struct Extension {
    typesafe: StandIn,
    state: State,
    address: String,
    storage: Storage,
}

impl Extension {
    async fn connected_to_matara() -> Self {
        let (stand_in, jev) = StandIn::start(StatusCode::OK, json!({"data": []})).await;
        let (state, address) = start(jev).await;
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
            typesafe: stand_in,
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

pub(crate) fn answer(storage: &mut BTreeMap<String, Value>, request: &Value) -> Value {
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
    let (_, jev) = StandIn::start(StatusCode::OK, json!({})).await;
    let (_, answer) = connect(jev).await;
    assert_eq!(
        answer,
        json!({
            "protocolVersion": 1,
            "hooks": [],
            "title": "TypeSafe AI",
            "decisionProviders": true,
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

    let answer = extension.add_key("+ts-test-key%0A", "owner").await;
    assert_eq!(answer.status(), 303);
    assert_eq!(answer.headers()["location"], "/settings");
    let bearer = extension.typesafe.requests.lock().unwrap()[0].0["authorization"].clone();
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
async fn a_key_typesafe_does_not_confirm_is_not_stored_or_shown() {
    let extension = Extension::connected_to_matara().await;
    let refused = "TypeSafe does not accept this API key.";
    for (status, answer, key, expected, message) in [
        (StatusCode::UNAUTHORIZED, wrong_key(), KEY, 422, refused),
        (StatusCode::FORBIDDEN, wrong_key(), KEY, 422, refused),
        (StatusCode::OK, json!({}), "ts%0Atest", 422, refused),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({}),
            KEY,
            502,
            "TypeSafe did not complete the request. Try again later.",
        ),
    ] {
        extension.typesafe.answer_with(status, answer);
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
async fn the_card_says_when_typesafe_no_longer_accepts_the_key() {
    let extension = Extension::connected_to_matara().await;
    extension.add_key(KEY, "owner").await;

    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    extension.typesafe.answer_with(unavailable, json!({}));
    assert!(extension.card().await.contains("<text>Connected</text>"));

    let status = StatusCode::UNAUTHORIZED;
    extension.typesafe.answer_with(status, wrong_key());
    let card = extension.card().await;
    assert!(
        card.contains("TypeSafe no longer accepts the API key."),
        "{card}"
    );
    assert!(card.contains("Add API key"), "{card}");
    assert!(card.contains("Remove key"), "{card}");
}
