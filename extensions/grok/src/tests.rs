use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, LazyLock, Mutex},
};

use axum::{
    Form, Json, Router,
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use ducktory_extension_sdk::{Extension as _, GeneratedMedia, MediaKind, MediaRequest, RpcError};
use futures_util::{SinkExt, StreamExt};
use openidconnect::{
    Audience, EmptyAdditionalClaims, EndUserEmail, IssuerUrl, JsonWebKeyId, PrivateSigningKey,
    StandardClaims, SubjectIdentifier,
    core::{
        CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet, CoreJwsSigningAlgorithm,
        CoreRsaPrivateSigningKey,
    },
};
use rand::{SeedableRng, rngs::StdRng};
use reqwest::{Client, Response, redirect::Policy};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Service, State, grok::Grok};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
const CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const IMAGE_URL: &str = "https://imgen.x.ai/xai-imgen/xai-tmp-imgen-1.jpeg";
const VIDEO_URL: &str = "https://vidgen.x.ai/xai-vidgen/xai-tmp-vidgen-1.mp4";
const NOT_SIGNED_IN: &str = "<stack><text>Not signed in to Grok.</text>\
    <button-link href=\"/connect\">Sign in with Grok</button-link></stack>";

static SIGNING_KEY: LazyLock<CoreRsaPrivateSigningKey> = LazyLock::new(|| {
    let pem = RsaPrivateKey::new(&mut StdRng::seed_from_u64(37), 2048)
        .unwrap()
        .to_pkcs1_pem(Default::default())
        .unwrap();
    CoreRsaPrivateSigningKey::from_pem(&pem, Some(JsonWebKeyId::new("key".into()))).unwrap()
});

type Forms = Arc<Mutex<Vec<HashMap<String, String>>>>;

/// What the stand-in for xAI answers with, and what it was sent.
#[derive(Clone)]
struct XAi {
    issuer: String,
    device_error: Arc<Mutex<Option<&'static str>>>,
    refresh_error: Arc<Mutex<Option<(StatusCode, &'static str)>>>,
    rotates: Arc<Mutex<bool>>,
    tells_account: Arc<Mutex<bool>>,
    revoke_status: Arc<Mutex<StatusCode>>,
    image: Arc<Mutex<(StatusCode, Value)>>,
    /// The answers to polls for a video, in turn.
    video: Arc<Mutex<VecDeque<(StatusCode, Value)>>>,
    media_requests: Arc<Mutex<Vec<(String, Value)>>>,
    model_calls: Arc<Mutex<Vec<Value>>>,
    search: Arc<Mutex<(StatusCode, Value)>>,
    /// How many of the next requests for the model list fail.
    lists_failing: Arc<Mutex<u8>>,
    forms: Forms,
}

impl XAi {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let xai = Self {
            issuer: format!("http://{}", listener.local_addr().unwrap()),
            device_error: Arc::new(Mutex::new(Some("authorization_pending"))),
            refresh_error: Arc::default(),
            rotates: Arc::new(Mutex::new(true)),
            tells_account: Arc::new(Mutex::new(true)),
            revoke_status: Arc::new(Mutex::new(StatusCode::OK)),
            image: Arc::new(Mutex::new((
                StatusCode::OK,
                json!({
                    "data": [{"url": IMAGE_URL, "mime_type": "image/jpeg"}],
                    "usage": {"cost_in_usd_ticks": 200000000},
                }),
            ))),
            video: Arc::default(),
            media_requests: Arc::default(),
            model_calls: Arc::default(),
            search: Arc::new(Mutex::new((StatusCode::OK, searched()))),
            lists_failing: Arc::default(),
            forms: Forms::default(),
        };
        let issuer = xai.issuer.clone();
        let discovery = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "device_authorization_endpoint": format!("{issuer}/device/code"),
            "token_endpoint": format!("{issuer}/token"),
            "revocation_endpoint": format!("{issuer}/revoke"),
            "jwks_uri": format!("{issuer}/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
        });
        let keys = CoreJsonWebKeySet::new(vec![SIGNING_KEY.as_verification_key()]);
        let (devices, tokens, revocations) = (xai.clone(), xai.clone(), xai.clone());
        let (media, polls, chat) = (xai.clone(), xai.clone(), xai.clone());
        let lists = xai.clone();
        let router = Router::new()
            .route(
                "/.well-known/openid-configuration",
                get(move || async move { Json(discovery) }),
            )
            .route("/jwks", get(move || async move { Json(keys) }))
            .route(
                "/device/code",
                post(move |Form(form)| async move { devices.device(form) }),
            )
            .route(
                "/token",
                post(move |Form(form)| async move { tokens.token(form) }),
            )
            .route(
                "/revoke",
                post(move |Form(form)| async move {
                    revocations.forms.lock().unwrap().push(form);
                    *revocations.revoke_status.lock().unwrap()
                }),
            )
            .route(
                "/v1/models",
                get(move || async move {
                    let mut failing = lists.lists_failing.lock().unwrap();
                    if *failing > 0 {
                        *failing -= 1;
                        return Err(StatusCode::SERVICE_UNAVAILABLE);
                    }
                    Ok(Json(json!({"data": [
                        {
                            "id": "grok-4.3", "aliases": ["grok-4.3-latest"], "created": 1,
                            "context_length": 1000000, "prompt_text_token_price": 12500,
                            "cached_prompt_text_token_price": 2000,
                            "completion_text_token_price": 25000,
                        },
                        {
                            "id": "grok-4.7", "aliases": [], "created": 2,
                            "context_length": 500000, "prompt_text_token_price": 20000,
                            "cached_prompt_text_token_price": 5000,
                            "completion_text_token_price": 60000,
                        },
                        {
                            "id": "grok-imagine-image", "aliases": [], "created": 3,
                            "context_length": 16000, "image_price": 200000000,
                        },
                    ]})))
                }),
            )
            .route(
                "/v1/responses",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        assert_eq!(headers["authorization"], "Bearer access-1");
                        let tool = body["tools"][0]["type"].as_str().unwrap_or_default();
                        let searches = ["web_search", "x_search"].contains(&tool);
                        chat.model_calls.lock().unwrap().push(body);
                        if searches {
                            let (status, answer) = chat.search.lock().unwrap().clone();
                            return (status, Json(answer)).into_response();
                        }
                        ([("content-type", "text/event-stream")], "data: {}\n\n").into_response()
                    },
                ),
            )
            .route(
                "/v1/{kind}/{action}",
                post(
                    move |Path((kind, action)): Path<(String, String)>,
                          headers: HeaderMap,
                          Json(body): Json<Value>| async move {
                        assert_eq!(headers["authorization"], "Bearer access-1");
                        let endpoint = format!("{kind}/{action}");
                        media.media_requests.lock().unwrap().push((endpoint, body));
                        let (status, answer) = match kind.as_str() {
                            "videos" => (StatusCode::OK, json!({"request_id": "video-1"})),
                            _ => media.image.lock().unwrap().clone(),
                        };
                        (status, Json(answer))
                    },
                ),
            )
            .route(
                "/v1/videos/video-1",
                get(move |headers: HeaderMap| async move {
                    assert_eq!(headers["authorization"], "Bearer access-1");
                    let (status, answer) = polls.video.lock().unwrap().pop_front().unwrap();
                    (status, Json(answer))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        xai
    }

    fn device(&self, form: HashMap<String, String>) -> Json<Value> {
        self.forms.lock().unwrap().push(form);
        Json(json!({
            "device_code": "a-device-code",
            "user_code": "ABCD-1234",
            "verification_uri": "https://xai.test/device",
            "verification_uri_complete": "https://xai.test/device?user_code=ABCD-1234",
            "expires_in": 300,
            "interval": 1,
        }))
    }

    fn token(&self, form: HashMap<String, String>) -> (StatusCode, Json<Value>) {
        let refused = |status, code| (status, Json(json!({"error": code})));
        let first = form["grant_type"] != "refresh_token";
        self.forms.lock().unwrap().push(form);
        if first {
            if let Some(code) = *self.device_error.lock().unwrap() {
                return refused(StatusCode::BAD_REQUEST, code);
            }
        } else if let Some((status, code)) = *self.refresh_error.lock().unwrap() {
            return refused(status, code);
        }
        let number = if first { 1 } else { 2 };
        let mut answer = json!({
            "access_token": format!("access-{number}"),
            "token_type": "Bearer",
            "expires_in": 21600,
        });
        if first || *self.rotates.lock().unwrap() {
            answer["refresh_token"] = json!(format!("refresh-{number}"));
        }
        if first && *self.tells_account.lock().unwrap() {
            answer["id_token"] = json!(self.id_token());
        }
        (StatusCode::OK, Json(answer))
    }

    fn id_token(&self) -> CoreIdToken {
        let now = std::time::SystemTime::now();
        let claims = CoreIdTokenClaims::new(
            IssuerUrl::new(self.issuer.clone()).unwrap(),
            vec![Audience::new(CLIENT_ID.into())],
            (now + std::time::Duration::from_secs(600)).into(),
            now.into(),
            StandardClaims::new(SubjectIdentifier::new("user-1".into()))
                .set_email(Some(EndUserEmail::new("ada@example.com".into()))),
            EmptyAdditionalClaims {},
        );
        CoreIdToken::new(
            claims,
            &*SIGNING_KEY,
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            None,
            None,
        )
        .unwrap()
    }

    fn last_form(&self) -> HashMap<String, String> {
        self.forms.lock().unwrap().last().unwrap().clone()
    }
}

fn searched() -> Value {
    let cited = |url, title| json!({"type": "url_citation", "url": url, "title": title, "start_index": 0, "end_index": 1});
    json!({
        "output": [
            {"type": "web_search_call", "status": "completed"},
            {"type": "message", "content": [{
                "type": "output_text",
                "text": "Ducks swim.[[1]](https://ducks.test/swim)",
                "annotations": [
                    cited("https://ducks.test/swim", "1"),
                    cited("https://ducks.test/fly", "How ducks fly"),
                    cited("https://ducks.test/swim", "1"),
                ],
            }]},
        ],
        "citations": ["https://ducks.test/fly", "https://ducks.test/eat", "https://ducks.test/nest"],
    })
}

fn searched_on_x() -> Value {
    json!({
        "output": [
            {"type": "custom_tool_call", "name": "x_keyword_search", "status": "completed"},
            {"type": "message", "content": [{
                "type": "output_text",
                "text": "Ducks swim.[[1]](https://x.com/i/status/1)",
                "annotations": [{
                    "type": "url_citation", "url": "https://x.com/i/status/1", "title": "1",
                    "start_index": 11, "end_index": 42,
                }],
            }]},
        ],
        "citations": [
            "https://x.com/i/user/7",
            "https://x.com/i/status/1",
            "https://x.com/ducks/status/2",
        ],
    })
}

#[derive(Default)]
struct Kept {
    storage: BTreeMap<String, Value>,
    timers: Vec<String>,
    files: Vec<Value>,
    work_item_ended: bool,
}

struct Extension {
    xai: XAi,
    state: State,
    address: String,
    matara: Arc<Mutex<Kept>>,
}

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

impl Extension {
    async fn connected_to_matara() -> Self {
        let xai = XAi::start().await;
        let grok = Grok::new(
            &xai.issuer,
            &format!("{}/v1", xai.issuer),
            std::time::Duration::from_millis(10),
        )
        .unwrap();
        let state = Arc::new(Service::new(EXTENSION_KEY.into(), grok));
        let address = serve(crate::router(state.clone(), crate::routes())).await;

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
        socket.next().await.unwrap().unwrap();
        let matara = Arc::<Mutex<Kept>>::default();
        let kept = matara.clone();
        tokio::spawn(async move {
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let answer = kept.lock().unwrap().answer(&request);
                socket
                    .send(Message::text(answer.to_string()))
                    .await
                    .unwrap();
            }
        });
        Self {
            xai,
            state,
            address,
            matara,
        }
    }

    async fn get(&self, path: &str, role: &str) -> Response {
        Client::builder()
            .redirect(Policy::none())
            .build()
            .unwrap()
            .get(format!("http://{}{path}", self.address))
            .bearer_auth(EXTENSION_KEY)
            .header("matara-user-role", role)
            .send()
            .await
            .unwrap()
    }

    async fn text(&self, path: &str) -> String {
        self.get(path, "owner").await.text().await.unwrap()
    }

    /// The first answer of `/code` that is not the page that waits.
    async fn answered(&self) -> Response {
        for _ in 0..100 {
            let answer = self.get("/code", "owner").await;
            if !answer.headers().contains_key("refresh") {
                return answer;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the sign-in did not end");
    }

    async fn sign_in(&self) {
        *self.xai.device_error.lock().unwrap() = None;
        self.get("/connect", "owner").await;
        assert_eq!(self.answered().await.headers()["location"], "/settings");
    }

    async fn sign_out(&self) -> Response {
        let state = self.state.sign_out_state.secret();
        self.get(&format!("/sign-out/{state}"), "owner").await
    }

    fn stored(&self, key: &str) -> Option<Value> {
        self.matara.lock().unwrap().storage.get(key).cloned()
    }

    fn expire(&self) {
        let mut matara = self.matara.lock().unwrap();
        let session = matara.storage.get_mut("session").unwrap();
        session["value"]["expires_at"] = json!(0);
    }

    async fn generate(&self, model: &str, input: Value) -> Result<GeneratedMedia, RpcError> {
        let request: MediaRequest = serde_json::from_value(json!({
            "workbenchId": "wb_1", "model": model, "input": input, "folder": "generated/7k2m",
        }))
        .unwrap();
        let matara = self.state.matara().unwrap();
        self.state.clone().generate_media(matara, request).await
    }

    async fn search(&self, query: &str, limit: u32) -> Result<Value, RpcError> {
        let matara = self.state.matara().unwrap();
        let search = serde_json::from_value(json!({
            "query": query, "limit": limit, "provider": "grok",
        }))
        .unwrap();
        let found = self.state.clone().search_web(matara, search).await?;
        Ok(json!(found))
    }

    async fn list_tools(&self) -> Vec<String> {
        let matara = self.state.matara().unwrap();
        let tools = self.state.clone().list_tools(matara).await.unwrap();
        tools.into_iter().map(|tool| tool.name).collect()
    }

    async fn call_tool(&self, name: &str, arguments: Value) -> Result<Value, RpcError> {
        let matara = self.state.matara().unwrap();
        let call = serde_json::from_value(json!({
            "workbenchId": "wb_1", "name": name, "arguments": arguments,
        }))
        .unwrap();
        self.state.clone().call_tool(matara, call).await
    }

    async fn get_inference(&self, params: Value) -> ducktory_extension_sdk::Reply {
        let matara = self.state.matara().unwrap();
        self.state.clone().get_inference(matara, params).await
    }

    async fn call_model(&self, key: &str, body: &Value) -> Response {
        Client::new()
            .post(format!("http://{}/v1/responses", self.address))
            .bearer_auth(EXTENSION_KEY)
            .header("matara-forwarded-authorization", format!("Bearer {key}"))
            .json(body)
            .send()
            .await
            .unwrap()
    }

    fn written(&self) -> Vec<Value> {
        self.matara.lock().unwrap().files.clone()
    }

    async fn fire_timer(&self) -> bool {
        let matara = self.state.matara().unwrap();
        self.state
            .clone()
            .timer_fired(matara, json!({}))
            .await
            .is_ok()
    }
}

impl Kept {
    fn answer(&mut self, request: &Value) -> Value {
        let params = &request["params"];
        let key = params["key"].as_str().unwrap_or_default();
        let result = match request["method"].as_str().unwrap() {
            "storage/get" => self.storage.get(key).cloned().unwrap_or(Value::Null),
            "storage/set" => {
                let entry = json!({"value": params["value"], "secret": params["secret"]});
                self.storage.insert(key.into(), entry);
                json!({})
            }
            "storage/delete" => {
                self.storage.remove(key);
                json!({})
            }
            "timer/create" => {
                self.timers.push(params["at"].as_str().unwrap().into());
                json!({"timerId": "tmr_1"})
            }
            "file/write" => {
                self.files.push(params.clone());
                json!({})
            }
            "workItem/get" => json!({"ended": self.work_item_ended}),
            other => panic!("unexpected {other}"),
        };
        json!({"jsonrpc": "2.0", "id": request["id"], "result": result})
    }
}

#[tokio::test]
async fn only_matara_and_owners_reach_the_routes() {
    let extension = Extension::connected_to_matara().await;
    for path in ["/settings", "/connect", "/code", "/sign-out/secret"] {
        assert_eq!(extension.get(path, "admin").await.status(), 403);
        let without_key = reqwest::get(format!("http://{}{path}", extension.address));
        assert_eq!(without_key.await.unwrap().status(), 401);
    }
}

#[tokio::test]
async fn an_owner_signs_in() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(extension.text("/settings").await, NOT_SIGNED_IN);
    let nothing_to_wait_for = extension.get("/code", "owner").await;
    assert_eq!(nothing_to_wait_for.headers()["location"], "/settings");

    let answer = extension.get("/connect", "owner").await;
    assert_eq!(answer.headers()["location"], "code");
    let form = extension.xai.forms.lock().unwrap()[0].clone();
    assert_eq!(form["client_id"], CLIENT_ID);
    assert_eq!(
        form["scope"],
        "openid profile email offline_access grok-cli:access api:access"
    );
    let waiting = extension.get("/code", "owner").await;
    assert_eq!(waiting.headers()["refresh"], "3");
    let page = waiting.text().await.unwrap();
    assert!(page.contains("<small>Code: ABCD-1234</small>"), "{page}");
    assert!(
        page.contains("href=\"https://xai.test/device?user_code=ABCD-1234\""),
        "{page}"
    );
    assert!(!page.contains("a-device-code"), "{page}");
    assert_eq!(extension.text("/settings").await, NOT_SIGNED_IN);

    *extension.xai.device_error.lock().unwrap() = None;
    let done = extension.answered().await;
    assert_eq!(done.headers()["location"], "/settings");
    let form = extension.xai.last_form();
    assert_eq!(
        form["grant_type"],
        "urn:ietf:params:oauth:grant-type:device_code"
    );
    assert_eq!(form["client_id"], CLIENT_ID);
    assert_eq!(form["device_code"], "a-device-code");

    assert_eq!(
        extension.stored("account").unwrap(),
        json!({"value": {"subject": "user-1", "email": "ada@example.com"}, "secret": false})
    );
    let session = extension.stored("session").unwrap();
    assert_eq!(session["secret"], true);
    assert_eq!(session["value"]["access_token"], "access-1");
    assert_eq!(session["value"]["refresh_token"], "refresh-1");
    assert_eq!(
        extension.text("/settings").await,
        format!(
            "<stack><facts><fact label=\"Grok subscription\">ada@example.com</fact></facts>\
             <button-link href=\"/sign-out/{}\">Sign out</button-link></stack>",
            extension.state.sign_out_state.secret()
        )
    );
}

#[tokio::test]
async fn an_account_xai_does_not_tell_is_still_signed_in() {
    let extension = Extension::connected_to_matara().await;
    *extension.xai.tells_account.lock().unwrap() = false;
    extension.sign_in().await;
    assert_eq!(extension.stored("account"), None);
    let card = extension.text("/settings").await;
    assert!(card.contains(">Signed in</fact>"), "{card}");
}

#[tokio::test]
async fn a_sign_in_that_xai_refuses_says_why() {
    let extension = Extension::connected_to_matara().await;
    for (code, text) in [
        ("access_denied", "The sign-in was not approved at xAI."),
        ("expired_token", "The code has expired."),
        ("server_error", "xAI did not complete the request."),
    ] {
        *extension.xai.device_error.lock().unwrap() = Some(code);
        extension.get("/connect", "owner").await;
        let page = extension.answered().await.text().await.unwrap();
        assert!(page.contains(text), "{page}");
        assert_eq!(extension.stored("session"), None);
    }
}

#[tokio::test]
async fn the_session_is_renewed_before_it_expires() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let timer = extension.matara.lock().unwrap().timers[0].clone();
    let format = &time::format_description::well_known::Rfc3339;
    let ahead = OffsetDateTime::parse(&timer, format).unwrap() - OffsetDateTime::now_utc();
    assert!((Duration::minutes(354)..=Duration::minutes(355)).contains(&ahead));

    assert!(extension.fire_timer().await);
    let session = extension.stored("session").unwrap();
    assert_eq!(session["value"]["access_token"], "access-1");

    extension.expire();
    assert!(extension.fire_timer().await);
    let form = extension.xai.last_form();
    assert_eq!(form["grant_type"], "refresh_token");
    assert_eq!(form["client_id"], CLIENT_ID);
    assert_eq!(form["refresh_token"], "refresh-1");
    let session = extension.stored("session").unwrap();
    assert_eq!(session["value"]["refresh_token"], "refresh-2");
    assert_eq!(session["secret"], true);
    assert_eq!(extension.matara.lock().unwrap().timers.len(), 2);

    *extension.xai.rotates.lock().unwrap() = false;
    extension.expire();
    assert!(extension.fire_timer().await);
    let session = extension.stored("session").unwrap();
    assert_eq!(session["value"]["refresh_token"], "refresh-2");
}

#[tokio::test]
async fn an_ended_session_asks_to_sign_in_again() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    extension.expire();
    let answer_with = |status, code| {
        *extension.xai.refresh_error.lock().unwrap() = Some((status, code));
    };
    answer_with(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable");
    assert!(!extension.fire_timer().await);
    assert!(extension.stored("session").is_some());

    answer_with(StatusCode::BAD_REQUEST, "invalid_grant");
    assert!(extension.fire_timer().await);
    assert_eq!(extension.stored("session"), None);
    let card = extension.text("/settings").await;
    assert!(card.contains("The Grok session has ended."), "{card}");

    extension.sign_in().await;
    assert!(extension.stored("session").is_some());
}

#[tokio::test]
async fn an_owner_signs_out() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let forged = extension.get("/sign-out/forged", "owner").await;
    assert_eq!(forged.status(), 403);
    assert!(extension.stored("session").is_some());

    let answer = extension.sign_out().await;
    assert_eq!(answer.headers()["location"], "/settings");
    let form = extension.xai.last_form();
    assert_eq!(form["token"], "refresh-1");
    assert_eq!(form["token_type_hint"], "refresh_token");
    assert_eq!(form["client_id"], CLIENT_ID);
    assert!(extension.matara.lock().unwrap().storage.is_empty());

    extension.sign_in().await;
    *extension.xai.revoke_status.lock().unwrap() = StatusCode::SERVICE_UNAVAILABLE;
    let page = extension.sign_out().await.text().await.unwrap();
    assert!(page.contains("Signed out here only"), "{page}");
    assert_eq!(extension.stored("session"), None);
}

#[tokio::test]
async fn every_model_says_what_it_takes() {
    let extension = Extension::connected_to_matara().await;
    let matara = extension.state.matara().unwrap();
    let service = &extension.state;
    let of = |kind| service.clone().list_media_models(matara.clone(), kind);
    let videos = of(Some(MediaKind::Video)).await.unwrap();
    assert!(videos.iter().all(|model| model.kind == MediaKind::Video));
    assert!(of(Some(MediaKind::Audio)).await.unwrap().is_empty());

    let models = of(None).await.unwrap();
    assert_eq!(models[0].name, "grok-imagine-image-2.0");
    assert!(models.len() > videos.len());
    for model in models {
        let details = service.clone().get_media_model(matara.clone(), model.name);
        let schema = details.await.unwrap().input_schema;
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["properties"]["prompt"].is_object());
        assert!(schema["properties"]["model"].is_null());
    }
    let unknown = service.clone().get_media_model(matara, "duck-1".into());
    assert_eq!(
        unknown.await.unwrap_err().message,
        "Grok has no media model duck-1."
    );
}

#[tokio::test]
async fn an_image_goes_from_xai_into_the_workbench() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let input = json!({"prompt": "A duck", "aspect_ratio": "21:9", "quality": "low"});
    let made = extension
        .generate("grok-imagine-image-2.0", input)
        .await
        .unwrap();
    assert_eq!(
        json!(made),
        json!({
            "files": [{"path": "generated/7k2m/image.jpg", "mediaType": "image/jpeg"}],
            "data": {
                "data": [{"url": IMAGE_URL, "mime_type": "image/jpeg"}],
                "usage": {"cost_in_usd_ticks": 200000000},
            },
        })
    );
    assert_eq!(
        extension.written(),
        [json!({"workbenchId": "wb_1", "path": "generated/7k2m/image.jpg", "from": IMAGE_URL})]
    );
    assert_eq!(
        *extension.xai.media_requests.lock().unwrap(),
        [(
            "images/generations".into(),
            json!({
                "model": "grok-imagine-image-2.0", "prompt": "A duck",
                "aspect_ratio": "21:9", "quality": "low",
            })
        )]
    );
}

#[tokio::test]
async fn input_images_are_edited() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    *extension.xai.image.lock().unwrap() = (
        StatusCode::OK,
        json!({"data": [
            {"url": IMAGE_URL, "mime_type": "image/jpeg"},
            {"url": IMAGE_URL, "mime_type": "image/png"},
        ]}),
    );
    for source in [
        json!({"image": {"url": IMAGE_URL}}),
        json!({"images": [{"url": IMAGE_URL}, {"file_id": "file-1"}]}),
    ] {
        let mut input = json!({"prompt": "Add a hat", "n": 2});
        input
            .as_object_mut()
            .unwrap()
            .extend(source.as_object().unwrap().clone());
        let made = extension
            .generate("grok-imagine-image", input.clone())
            .await
            .unwrap();
        assert_eq!(
            json!(made.files),
            json!([
                {"path": "generated/7k2m/image-1.jpg", "mediaType": "image/jpeg"},
                {"path": "generated/7k2m/image-2.png", "mediaType": "image/png"},
            ])
        );
        input["model"] = json!("grok-imagine-image");
        assert_eq!(
            extension.xai.media_requests.lock().unwrap().pop().unwrap(),
            ("images/edits".into(), input)
        );
    }
}

#[tokio::test]
async fn a_video_is_waited_for() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let done = json!({
        "status": "done", "progress": 100, "model": "grok-imagine-video",
        "video": {"url": VIDEO_URL, "duration": 1, "respect_moderation": true},
        "usage": {"cost_in_usd_ticks": 500000000},
    });
    for (model, endpoint) in [
        ("grok-imagine-video", "videos/generations"),
        ("grok-imagine-video/edits", "videos/edits"),
        ("grok-imagine-video/extensions", "videos/extensions"),
    ] {
        extension.xai.video.lock().unwrap().extend([
            (StatusCode::ACCEPTED, json!({"status": "pending"})),
            (StatusCode::BAD_GATEWAY, json!({})),
            (StatusCode::OK, done.clone()),
        ]);
        let made = extension
            .generate(model, json!({"prompt": "A duck swims"}))
            .await
            .unwrap();
        assert_eq!(
            json!(made),
            json!({
                "files": [{"path": "generated/7k2m/video.mp4", "mediaType": "video/mp4"}],
                "data": done,
            })
        );
        assert_eq!(
            extension.xai.media_requests.lock().unwrap().pop().unwrap(),
            (
                endpoint.into(),
                json!({"model": "grok-imagine-video", "prompt": "A duck swims"})
            )
        );
    }
    assert_eq!(
        extension.written()[0],
        json!({"workbenchId": "wb_1", "path": "generated/7k2m/video.mp4", "from": VIDEO_URL})
    );
}

#[tokio::test]
async fn an_agent_reads_why_there_is_no_file() {
    let extension = Extension::connected_to_matara().await;
    let input = json!({"prompt": "A duck"});
    let failure = async |model: &str| {
        let made = extension.generate(model, input.clone()).await;
        made.unwrap_err().message
    };
    let unsigned = failure("grok-imagine-image").await;
    assert!(unsigned.starts_with("Not signed in to Grok."));
    assert!(extension.xai.media_requests.lock().unwrap().is_empty());

    extension.sign_in().await;
    for (status, answer, message) in [
        (
            StatusCode::FORBIDDEN,
            json!({"code": "permission-denied", "error": "No active Grok subscription."}),
            "xAI refused (403 Forbidden): No active Grok subscription.",
        ),
        (
            StatusCode::BAD_GATEWAY,
            json!({}),
            "xAI refused (502 Bad Gateway).",
        ),
        (
            StatusCode::OK,
            json!({"data": []}),
            "xAI answered without a file.",
        ),
    ] {
        *extension.xai.image.lock().unwrap() = (status, answer);
        assert_eq!(failure("grok-imagine-image").await, message);
    }
    for (status, answer, message) in [
        (
            StatusCode::OK,
            json!({"status": "failed", "error": {"code": "invalid_argument", "message": "Bad image."}}),
            "xAI could not make the video: Bad image.",
        ),
        (
            StatusCode::OK,
            json!({"status": "done", "video": {"url": "", "duration": 1, "respect_moderation": false}}),
            "xAI withheld the video because of its moderation rules.",
        ),
        (
            StatusCode::NOT_FOUND,
            json!({"error": "Unknown request."}),
            "xAI refused (404 Not Found): Unknown request.",
        ),
    ] {
        extension
            .xai
            .video
            .lock()
            .unwrap()
            .push_back((status, answer));
        assert_eq!(failure("grok-imagine-video").await, message);
    }
    assert!(extension.written().is_empty());
}

#[tokio::test]
async fn a_work_item_gets_a_model_and_a_key_of_its_own() {
    let extension = Extension::connected_to_matara().await;
    let wanted = json!({"workItemId": "wi_1", "model": "grok-4.3-latest"});
    let refused = extension.get_inference(wanted.clone()).await.unwrap_err();
    assert!(refused.message.contains("signed in"));

    extension.sign_in().await;
    *extension.xai.lists_failing.lock().unwrap() = 1;
    let given = extension.get_inference(wanted).await.unwrap();
    assert_eq!(given["path"], "/v1");
    assert_eq!(given["api"], "responses");
    assert_eq!(
        given["model"],
        json!({"id": "grok-4.3", "input": 1.25, "output": 2.5, "cachedRead": 0.2, "contextWindow": 1000000})
    );
    let newest = extension.get_inference(json!({"workItemId": "wi_1"})).await;
    assert_eq!(newest.unwrap()["model"]["id"], "grok-4.7");
    let image = json!({"workItemId": "wi_1", "model": "grok-imagine-image"});
    let error = extension.get_inference(image).await.unwrap_err();
    assert!(error.message.ends_with("It offers: grok-4.7, grok-4.3."));

    *extension.xai.lists_failing.lock().unwrap() = 3;
    let down = extension.get_inference(json!({"workItemId": "wi_1"})).await;
    assert_eq!(
        down.unwrap_err().message,
        "xAI refused (503 Service Unavailable)."
    );

    let key = given["key"].as_str().unwrap();
    let body = json!({"model": "grok-4.3", "input": [], "tools": [{"type": "function"}]});
    let answer = extension.call_model(key, &body).await;
    assert_eq!(answer.headers()["content-type"], "text/event-stream");
    assert_eq!(answer.text().await.unwrap(), "data: {}\n\n");

    for wrong in ["", "wi_1", &key.replace("wi_1", "wi_2")] {
        assert_eq!(extension.call_model(wrong, &body).await.status(), 401);
    }
    extension.matara.lock().unwrap().work_item_ended = true;
    assert_eq!(extension.call_model(key, &body).await.status(), 401);
    assert_eq!(*extension.xai.model_calls.lock().unwrap(), [body]);
}

#[tokio::test]
async fn a_search_gives_xais_answer_and_its_sources() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let found = extension.search("Do ducks swim?", 3).await.unwrap();
    assert_eq!(
        found,
        json!({
            "answer": "Ducks swim.[[1]](https://ducks.test/swim)",
            "results": [
                {"title": "https://ducks.test/swim", "url": "https://ducks.test/swim", "snippet": ""},
                {"title": "How ducks fly", "url": "https://ducks.test/fly", "snippet": ""},
                {"title": "https://ducks.test/eat", "url": "https://ducks.test/eat", "snippet": ""},
            ],
        })
    );
    assert_eq!(
        *extension.xai.model_calls.lock().unwrap(),
        [json!({
            "model": "grok-4.7",
            "input": [{"role": "user", "content": "Do ducks swim?"}],
            "tools": [{"type": "web_search"}],
            "store": false,
        })]
    );
}

#[tokio::test]
async fn an_agent_reads_why_there_is_no_search() {
    let extension = Extension::connected_to_matara().await;
    let unsigned = extension.search("ducks", 5).await.unwrap_err();
    assert!(unsigned.message.starts_with("Not signed in to Grok."));
    assert!(extension.xai.model_calls.lock().unwrap().is_empty());

    extension.sign_in().await;
    for (status, answer, message) in [
        (
            StatusCode::FORBIDDEN,
            json!({"code": "permission-denied", "error": "Web search is not part of this plan."}),
            "xAI refused (403 Forbidden): Web search is not part of this plan.",
        ),
        (
            StatusCode::OK,
            json!({"output": []}),
            "xAI answered without a text or a source.",
        ),
    ] {
        *extension.xai.search.lock().unwrap() = (status, answer);
        let refused = extension.search("ducks", 5).await.unwrap_err();
        assert_eq!(refused.message, message);
    }
}

#[tokio::test]
async fn the_web_provider_is_offered_while_signed_in() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(extension.state.initialize()["webProviders"], true);
    let listed = async || {
        let matara = extension.state.matara().unwrap();
        let providers = extension.state.clone().list_web_providers(matara);
        json!(providers.await.unwrap())
    };
    assert_eq!(listed().await, json!([]));
    extension.sign_in().await;
    assert_eq!(
        listed().await,
        json!([{"name": "grok", "search": true, "fetch": false}])
    );
    extension.sign_out().await;
    assert_eq!(listed().await, json!([]));
}

#[tokio::test]
async fn the_x_search_tool_is_listed_while_signed_in() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(extension.state.initialize()["tools"], true);
    assert!(extension.list_tools().await.is_empty());
    extension.sign_in().await;
    assert_eq!(extension.list_tools().await, ["x_search"]);
    extension.sign_out().await;
    assert!(extension.list_tools().await.is_empty());
}

#[tokio::test]
async fn x_search_gives_xais_answer_and_the_posts() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    *extension.xai.search.lock().unwrap() = (StatusCode::OK, searched_on_x());
    let arguments = json!({
        "query": "Do ducks swim?",
        "allowed_x_handles": ["ducks"],
        "from_date": "2026-09-01",
        "to_date": "2026-10-01",
    });
    let found = extension.call_tool("x_search", arguments).await.unwrap();
    assert_eq!(
        found,
        json!({
            "answer": "Ducks swim.[[1]](https://x.com/i/status/1)",
            "citations": ["https://x.com/i/status/1", "https://x.com/ducks/status/2"],
        })
    );
    let excluding = json!({"query": "ducks", "excluded_x_handles": ["geese"]});
    extension.call_tool("x_search", excluding).await.unwrap();
    let asked = |query: &str, tool: Value| {
        json!({
            "model": "grok-4.7",
            "input": [{"role": "user", "content": query}],
            "tools": [tool],
            "store": false,
        })
    };
    assert_eq!(
        *extension.xai.model_calls.lock().unwrap(),
        [
            asked(
                "Do ducks swim?",
                json!({
                    "type": "x_search",
                    "allowed_x_handles": ["ducks"],
                    "from_date": "2026-09-01",
                    "to_date": "2026-10-01",
                })
            ),
            asked(
                "ducks",
                json!({"type": "x_search", "excluded_x_handles": ["geese"]})
            ),
        ]
    );
}

#[tokio::test]
async fn an_agent_reads_why_x_search_fails() {
    let extension = Extension::connected_to_matara().await;
    let query = json!({"query": "ducks"});
    let unsigned = extension.call_tool("x_search", query.clone()).await;
    assert!(
        unsigned
            .unwrap_err()
            .message
            .starts_with("Not signed in to Grok.")
    );

    extension.sign_in().await;
    for (name, arguments, message) in [
        ("x_post", query.clone(), "Grok has no tool x_post."),
        (
            "x_search",
            json!({"query": "ducks", "from_date": "last week"}),
            "last week is not a date written as YYYY-MM-DD.",
        ),
    ] {
        let refused = extension.call_tool(name, arguments).await.unwrap_err();
        assert_eq!(refused.message, message);
    }
    let unknown = extension
        .call_tool("x_search", json!({"words": "ducks"}))
        .await;
    assert!(
        unknown
            .unwrap_err()
            .message
            .starts_with("Unreadable arguments")
    );
    assert!(extension.xai.model_calls.lock().unwrap().is_empty());

    *extension.xai.search.lock().unwrap() = (StatusCode::OK, json!({"output": []}));
    let empty = extension.call_tool("x_search", query).await.unwrap_err();
    assert_eq!(empty.message, "xAI answered without a text or a source.");
}
