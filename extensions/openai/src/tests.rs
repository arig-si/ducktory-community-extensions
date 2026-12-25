use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Service, openai::OpenAi, settings};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
const API_KEY: &str = "sk-test-key";

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(crate) type Requests = Arc<Mutex<Vec<(HeaderMap, Value)>>>;

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

/// A stand-in for OpenAI that gives every request the same answer.
pub(crate) async fn openai(status: StatusCode, answer: Value) -> (OpenAi, Requests) {
    let requests = Requests::default();
    let (models, images) = (requests.clone(), requests.clone());
    let image = answer.clone();
    let router = Router::new()
        .route(
            "/v1/models",
            get(move |headers: HeaderMap| async move {
                models.lock().unwrap().push((headers, Value::Null));
                (status, Json(answer))
            }),
        )
        .route(
            "/v1/images/generations",
            post(
                move |headers: HeaderMap, Json(body): Json<Value>| async move {
                    images.lock().unwrap().push((headers, body));
                    (status, Json(image))
                },
            ),
        );
    let api = format!("http://{}/v1", serve(router).await);
    (OpenAi::new(&api, API_KEY.into()).unwrap(), requests)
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

async fn extension(openai: Option<OpenAi>) -> String {
    let state = Arc::new(Service::new(EXTENSION_KEY.into(), openai));
    serve(crate::router(state, settings::routes())).await
}

async fn card(openai: Option<OpenAi>) -> (u16, String) {
    let answer = Client::new()
        .get(format!("http://{}/settings", extension(openai).await))
        .bearer_auth(EXTENSION_KEY)
        .header("matara-user-role", "owner")
        .send()
        .await
        .unwrap();
    (answer.status().as_u16(), answer.text().await.unwrap())
}

/// A connection as Matara makes it, and the Extension's answer to `initialize`.
pub(crate) async fn connect(openai: Option<OpenAi>) -> (Socket, Value) {
    let mut request = format!("ws://{}/matara", extension(openai).await)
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

#[tokio::test]
async fn it_introduces_itself_to_matara() {
    let (_, answer) = connect(None).await;
    assert_eq!(
        answer,
        json!({
            "protocolVersion": 1,
            "hooks": [],
            "title": "OpenAI",
            "ui": {"settings": "/settings"},
        })
    );
}

#[tokio::test]
async fn it_offers_its_models_when_it_has_a_key() {
    let (openai, _) = openai(StatusCode::OK, json!({})).await;
    let (_, answer) = connect(Some(openai)).await;
    let models = answer["models"].as_array().unwrap();
    assert_eq!(models.len(), 4);
    assert_eq!(models[0]["name"], "gpt-image-2.6-flare");
    assert_eq!(models[0]["output"], "image");
    assert_eq!(
        models[0]["parameters"]["resolution"],
        json!(["1K", "2K", "4K"])
    );
}

#[tokio::test]
async fn only_matara_and_owners_reach_the_card() {
    let url = format!("http://{}/settings", extension(None).await);
    let without_key = reqwest::get(&url).await.unwrap();
    assert_eq!(without_key.status(), 401);
    let admin = Client::new()
        .get(&url)
        .bearer_auth(EXTENSION_KEY)
        .header("matara-user-role", "admin");
    assert_eq!(admin.send().await.unwrap().status(), 403);
}

#[tokio::test]
async fn the_card_says_whether_openai_accepts_the_key() {
    let (_, none) = card(None).await;
    assert!(none.contains("No OpenAI API key is set."), "{none}");

    let (accepting, requests) = openai(StatusCode::OK, json!({"data": []})).await;
    let (_, accepted) = card(Some(accepting)).await;
    assert_eq!(
        accepted,
        "<stack><text>The API key is set and OpenAI accepts it.</text></stack>"
    );
    let bearer = requests.lock().unwrap()[0].0["authorization"].clone();
    assert_eq!(bearer, format!("Bearer {API_KEY}"));

    let (refusing, _) = openai(StatusCode::UNAUTHORIZED, wrong_key()).await;
    let (_, refused) = card(Some(refusing)).await;
    assert_eq!(
        refused,
        "<stack><text>The API key is set, but OpenAI refuses it: invalid_api_key</text></stack>"
    );

    let (failing, _) = openai(StatusCode::SERVICE_UNAVAILABLE, json!({})).await;
    assert_eq!(card(Some(failing)).await.0, 502);
}

#[tokio::test]
async fn an_image_is_openais_answer_unchanged() {
    let answer =
        json!({"created": 1, "data": [{"b64_json": "aW1hZ2U="}], "usage": {"total_tokens": 7}});
    let (openai, requests) = openai(StatusCode::OK, answer.clone()).await;
    let request = json!({"model": "an-image-model", "prompt": "A duck"});
    assert_eq!(openai.generate_image(&request).await.unwrap(), answer);
    let (headers, body) = requests.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], format!("Bearer {API_KEY}"));
    assert_eq!(body, request);
}

#[tokio::test]
async fn a_refused_image_gives_openais_reason_but_never_the_key() {
    let reason = json!({"error": {"code": "billing_hard_limit_reached", "message": "Billing hard limit has been reached."}});
    let (limited, requests) = openai(StatusCode::BAD_REQUEST, reason).await;
    let failure = limited.generate_image(&json!({})).await.unwrap_err();
    assert_eq!(
        failure.1,
        "OpenAI generated no image: Billing hard limit has been reached."
    );
    assert_eq!(requests.lock().unwrap().len(), 1);

    let (refusing, _) = openai(StatusCode::UNAUTHORIZED, wrong_key()).await;
    let failure = refusing.generate_image(&json!({})).await.unwrap_err();
    assert_eq!(failure.1, "OpenAI generated no image: invalid_api_key");
}
