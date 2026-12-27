use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, LazyLock, Mutex},
};

use axum::{
    Form, Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use ducktory_extension_sdk::{Extension as _, RpcError, WebSearch};
use futures_util::{SinkExt, StreamExt};
use openidconnect::{
    Audience, EmptyAdditionalClaims, EndUserEmail, IssuerUrl, JsonWebKeyId, Nonce,
    PrivateSigningKey, StandardClaims, SubjectIdentifier,
    core::{
        CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet, CoreJwsSigningAlgorithm,
        CoreRsaPrivateSigningKey,
    },
    url::Url,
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

use crate::{Service, State, chatgpt::ChatGpt};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
const RETURN: &str = "http://127.0.0.1:4100/ext/chatgpt/return";
const CARD_TEXT: &str = "<text tone=\"muted\">This sign-in is OpenAI's offer for open-source, locally hosted apps and eligible Plus and Pro accounts. The account is for this installation's one owner and must not be shared with other people.</text>";

static SIGNING_KEY: LazyLock<CoreRsaPrivateSigningKey> = LazyLock::new(|| {
    let pem = RsaPrivateKey::new(&mut StdRng::seed_from_u64(37), 2048)
        .unwrap()
        .to_pkcs1_pem(Default::default())
        .unwrap();
    CoreRsaPrivateSigningKey::from_pem(&pem, Some(JsonWebKeyId::new("key".into()))).unwrap()
});

type Forms = Arc<Mutex<Vec<HashMap<String, String>>>>;

/// What the stand-in for OpenAI answers with, and what it was sent.
#[derive(Clone)]
struct OpenAi {
    issuer: String,
    nonce: Arc<Mutex<String>>,
    subject: Arc<Mutex<&'static str>>,
    scope: Arc<Mutex<&'static str>>,
    expires_in: Arc<Mutex<u64>>,
    refresh_error: Arc<Mutex<Option<(StatusCode, &'static str)>>>,
    revoke_status: Arc<Mutex<StatusCode>>,
    forms: Forms,
    model_calls: Arc<Mutex<Vec<(String, Value)>>>,
    answer: Arc<Mutex<(StatusCode, String)>>,
}

impl OpenAi {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let openai = Self {
            issuer: format!("http://{}", listener.local_addr().unwrap()),
            nonce: Arc::default(),
            subject: Arc::new(Mutex::new("user-1")),
            scope: Arc::new(Mutex::new(
                "chatgpt.tokens.use.direct email offline_access openid profile resource.invoke",
            )),
            expires_in: Arc::new(Mutex::new(3600)),
            refresh_error: Arc::default(),
            revoke_status: Arc::new(Mutex::new(StatusCode::OK)),
            forms: Forms::default(),
            model_calls: Arc::default(),
            answer: Arc::new(Mutex::new((StatusCode::OK, "data: {}\n\n".into()))),
        };
        let issuer = openai.issuer.clone();
        let discovery = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "revocation_endpoint": format!("{issuer}/revoke"),
            "jwks_uri": format!("{issuer}/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
        });
        let keys = CoreJsonWebKeySet::new(vec![SIGNING_KEY.as_verification_key()]);
        let (tokens, revocations, models) = (openai.clone(), openai.clone(), openai.clone());
        let router =
            Router::new()
                .route(
                    "/.well-known/openid-configuration",
                    get(move || async move { Json(discovery) }),
                )
                .route(
                    "/v1/models",
                    get(|| async {
                        Json(json!({"models": [
                            {"slug": "hidden", "visibility": "hide"},
                            {"slug": "gpt-6.2-sol", "visibility": "list", "context_window": 500000},
                            {"slug": "unpriced", "visibility": "list"},
                        ]}))
                    }),
                )
                .route(
                    "/v1/responses",
                    post(
                        move |headers: HeaderMap, Json(body): Json<Value>| async move {
                            let bearer = headers["authorization"].to_str().unwrap().to_owned();
                            models.model_calls.lock().unwrap().push((bearer, body));
                            let (status, answer) = models.answer.lock().unwrap().clone();
                            (status, [("content-type", "text/event-stream")], answer)
                        },
                    ),
                )
                .route("/jwks", get(move || async move { Json(keys) }))
                .route(
                    "/token",
                    post(
                        move |Form(form): Form<HashMap<String, String>>| async move {
                            tokens.token(form)
                        },
                    ),
                )
                .route(
                    "/revoke",
                    post(
                        move |Form(form): Form<HashMap<String, String>>| async move {
                            revocations.forms.lock().unwrap().push(form);
                            *revocations.revoke_status.lock().unwrap()
                        },
                    ),
                );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        openai
    }

    fn token(&self, form: HashMap<String, String>) -> (StatusCode, Json<Value>) {
        let mut forms = self.forms.lock().unwrap();
        forms.push(form.clone());
        let number = forms.len();
        let mut answer = json!({
            "access_token": format!("access-{number}"),
            "refresh_token": format!("refresh-{number}"),
            "token_type": "Bearer",
            "expires_in": *self.expires_in.lock().unwrap(),
            "scope": *self.scope.lock().unwrap(),
        });
        if form["grant_type"] == "authorization_code" {
            answer["id_token"] = json!(self.id_token(&form["client_id"]));
        } else if let Some((status, code)) = *self.refresh_error.lock().unwrap() {
            return (status, Json(json!({"error": code})));
        }
        (StatusCode::OK, Json(answer))
    }

    fn id_token(&self, client_id: &str) -> CoreIdToken {
        let subject = SubjectIdentifier::new((*self.subject.lock().unwrap()).into());
        let now = std::time::SystemTime::now();
        let claims = CoreIdTokenClaims::new(
            IssuerUrl::new(self.issuer.clone()).unwrap(),
            vec![Audience::new(client_id.into())],
            (now + std::time::Duration::from_secs(600)).into(),
            now.into(),
            StandardClaims::new(subject)
                .set_email(Some(EndUserEmail::new("ada@example.com".into()))),
            EmptyAdditionalClaims {},
        )
        .set_nonce(Some(Nonce::new(self.nonce.lock().unwrap().clone())));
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

#[derive(Default)]
struct Kept {
    storage: BTreeMap<String, Value>,
    timers: Vec<String>,
    work_item_ended: bool,
}

struct Extension {
    openai: OpenAi,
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
        let openai = OpenAi::start().await;
        let chatgpt = ChatGpt::new(&openai.issuer, &format!("{}/v1", openai.issuer)).unwrap();
        let state = Arc::new(Service::new(EXTENSION_KEY.into(), chatgpt, 4100));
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
            openai,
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
            .header("matara-base-url", "https://ducktory.localhost/ext/chatgpt/")
            .send()
            .await
            .unwrap()
    }

    async fn card(&self) -> String {
        self.get("/settings", "owner").await.text().await.unwrap()
    }

    /// The query of the page at OpenAI that `/connect` opens.
    async fn connect(&self) -> HashMap<String, String> {
        let answer = self.get("/connect", "owner").await;
        let url = Url::parse(answer.headers()["location"].to_str().unwrap()).unwrap();
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        *self.openai.nonce.lock().unwrap() = query["nonce"].clone();
        query
    }

    async fn come_back(&self, query: &str) -> Response {
        self.get(&format!("/callback?{query}"), "owner").await
    }

    async fn sign_in(&self) -> Response {
        let state = &self.connect().await["state"];
        self.come_back(&format!("code=a-code&client_id=oaiapp_1&state={state}"))
            .await
    }

    async fn sign_out(&self) -> Response {
        let state = self.state.sign_out_state.secret();
        self.get(&format!("/sign-out/{state}"), "owner").await
    }

    fn stored(&self, key: &str) -> Option<Value> {
        self.matara.lock().unwrap().storage.get(key).cloned()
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
            "workItem/get" => json!({"ended": self.work_item_ended}),
            other => panic!("unexpected {other}"),
        };
        json!({"jsonrpc": "2.0", "id": request["id"], "result": result})
    }
}

#[tokio::test]
async fn only_matara_and_owners_reach_the_routes() {
    let extension = Extension::connected_to_matara().await;
    for path in ["/settings", "/connect", "/callback", "/sign-out/secret"] {
        assert_eq!(extension.get(path, "admin").await.status(), 403);
        let without_key = reqwest::get(format!("http://{}{path}", extension.address));
        assert_eq!(without_key.await.unwrap().status(), 401);
    }
}

#[tokio::test]
async fn an_owner_signs_in() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(
        extension.card().await,
        format!(
            "<stack><text>Not signed in to ChatGPT.</text>{CARD_TEXT}\
             <button-link href=\"/connect\">Sign in with ChatGPT</button-link></stack>"
        )
    );

    let query = extension.connect().await;
    let host_id = extension.stored("host_id").unwrap()["value"].clone();
    assert!(host_id.as_str().unwrap().starts_with("urn:uuid:"));
    assert_eq!(json!(query["ext_agent_host_id"]), host_id);
    assert_eq!(query["client_id"], "dynamic_agent_client");
    assert_eq!(query["agent_name_hint"], "Ducktory");
    assert_eq!(query["redirect_uri"], RETURN);
    assert_eq!(query["resource"], "https://api.openai.com/v1");
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(
        query["scope"],
        "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
    );

    let state = &query["state"];
    let callback = format!("code=a-code&client_id=oaiapp_1&state={state}");
    let answer = extension.come_back(&callback).await;
    assert_eq!(answer.headers()["location"], "/settings");
    assert_eq!(extension.come_back(&callback).await.status(), 403);
    let form = extension.openai.last_form();
    assert_eq!(form["client_id"], "oaiapp_1");
    assert_eq!(form["code"], "a-code");
    assert_eq!(form["redirect_uri"], RETURN);
    assert_eq!(form["resource"], "https://api.openai.com/v1");
    assert!(form.contains_key("code_verifier"));

    assert_eq!(
        extension.stored("account").unwrap(),
        json!({
            "value": {"client_id": "oaiapp_1", "subject": "user-1", "email": "ada@example.com"},
            "secret": false
        })
    );
    let session = extension.stored("session").unwrap();
    assert_eq!(session["secret"], true);
    assert_eq!(session["value"]["access_token"], "access-1");
    assert_eq!(session["value"]["refresh_token"], "refresh-1");
    assert_eq!(
        extension.card().await,
        format!(
            "<stack><facts><fact label=\"ChatGPT account\">ada@example.com</fact></facts>{CARD_TEXT}\
             <button-link href=\"/sign-out/{}\">Sign out</button-link></stack>",
            extension.state.sign_out_state.secret()
        )
    );
}

#[tokio::test]
async fn the_return_moves_a_visitor_on_to_the_callback() {
    let extension = Extension::connected_to_matara().await;
    let answer = Client::builder()
        .redirect(Policy::none())
        .build()
        .unwrap()
        .get(format!(
            "http://{}/return?code=a-code&state=a%20b",
            extension.address
        ))
        .bearer_auth(EXTENSION_KEY)
        .header("matara-base-url", "http://localhost:4100/ext/chatgpt/")
        .send()
        .await
        .unwrap();
    assert_eq!(
        answer.headers()["location"],
        "http://localhost:4100/ext/chatgpt/callback?code=a-code&state=a%20b"
    );
}

#[tokio::test]
async fn a_return_that_does_not_fit_signs_nobody_in() {
    let extension = Extension::connected_to_matara().await;
    let forged = "code=a-code&client_id=oaiapp_1&state=forged";
    assert_eq!(extension.come_back(forged).await.status(), 403);

    let state = &extension.connect().await["state"];
    assert_eq!(extension.come_back(forged).await.status(), 403);
    let denied = format!("error=access_denied&state={state}");
    assert_eq!(extension.come_back(&denied).await.status(), 409);

    let state = &extension.connect().await["state"];
    *extension.openai.nonce.lock().unwrap() = "another".into();
    let callback = format!("code=a-code&client_id=oaiapp_1&state={state}");
    assert_eq!(extension.come_back(&callback).await.status(), 502);

    *extension.openai.scope.lock().unwrap() = "openid profile email";
    assert_eq!(extension.sign_in().await.status(), 409);
    assert_eq!(extension.stored("account"), None);
    assert_eq!(extension.stored("session"), None);
}

#[tokio::test]
async fn the_session_is_renewed_before_it_expires() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let timer = extension.matara.lock().unwrap().timers[0].clone();
    let format = &time::format_description::well_known::Rfc3339;
    let ahead = OffsetDateTime::parse(&timer, format).unwrap() - OffsetDateTime::now_utc();
    assert!((Duration::minutes(49)..=Duration::minutes(50)).contains(&ahead));

    assert!(extension.fire_timer().await);
    let session = extension.stored("session").unwrap();
    assert_eq!(session["value"]["access_token"], "access-1");

    expire(&extension);
    assert!(extension.fire_timer().await);
    let form = extension.openai.last_form();
    assert_eq!(form["grant_type"], "refresh_token");
    assert_eq!(form["client_id"], "oaiapp_1");
    assert_eq!(form["refresh_token"], "refresh-1");
    assert_eq!(form["resource"], "https://api.openai.com/v1");
    let session = extension.stored("session").unwrap();
    assert_eq!(session["value"]["refresh_token"], "refresh-2");
    assert_eq!(session["secret"], true);
    assert_eq!(extension.matara.lock().unwrap().timers.len(), 2);
}

#[tokio::test]
async fn an_ended_session_asks_the_same_account_to_sign_in_again() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    expire(&extension);
    let answer_with = |status, code| {
        *extension.openai.refresh_error.lock().unwrap() = Some((status, code));
    };
    answer_with(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable");
    assert!(!extension.fire_timer().await);
    assert!(extension.stored("session").is_some());

    answer_with(StatusCode::BAD_REQUEST, "refresh_token_expired");
    assert!(extension.fire_timer().await);
    assert_eq!(extension.stored("session"), None);
    let card = extension.card().await;
    assert!(card.contains("The ChatGPT session has ended."), "{card}");
    assert!(card.contains(CARD_TEXT), "{card}");

    let query = extension.connect().await;
    assert_eq!(query["client_id"], "oaiapp_1");
    assert!(!query.contains_key("agent_name_hint"));
    *extension.openai.subject.lock().unwrap() = "user-2";
    assert_eq!(extension.sign_in().await.status(), 409);
    assert_eq!(extension.stored("session"), None);

    *extension.openai.subject.lock().unwrap() = "user-1";
    let state = &extension.connect().await["state"];
    let without_client_id = format!("code=a-code&state={state}");
    let answer = extension.come_back(&without_client_id).await;
    assert_eq!(answer.headers()["location"], "/settings");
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
    let form = extension.openai.last_form();
    assert_eq!(form["token"], "refresh-1");
    assert_eq!(form["token_type_hint"], "refresh_token");
    assert_eq!(form["client_id"], "oaiapp_1");
    let keys: Vec<_> = extension
        .matara
        .lock()
        .unwrap()
        .storage
        .keys()
        .cloned()
        .collect();
    assert_eq!(keys, ["host_id"]);

    extension.sign_in().await;
    *extension.openai.revoke_status.lock().unwrap() = StatusCode::SERVICE_UNAVAILABLE;
    let page = extension.sign_out().await.text().await.unwrap();
    assert!(page.contains("Signed out here only"), "{page}");
    assert_eq!(extension.stored("session"), None);
}

fn expire(extension: &Extension) {
    let mut matara = extension.matara.lock().unwrap();
    let session = matara.storage.get_mut("session").unwrap();
    session["value"]["expires_at"] = json!(0);
}

impl Extension {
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
}

#[tokio::test]
async fn a_work_item_gets_a_model_and_a_key_of_its_own() {
    let extension = Extension::connected_to_matara().await;
    let sol = json!({"workItemId": "wi_1", "model": "gpt-6.2-sol"});
    let refused = extension.get_inference(sol.clone()).await.unwrap_err();
    assert!(refused.message.contains("signed in"));

    extension.sign_in().await;
    let given = extension.get_inference(sol).await.unwrap();
    assert_eq!(given["path"], "/v1");
    assert_eq!(given["api"], "responses");
    assert_eq!(
        given["model"],
        json!({"id": "gpt-6.2-sol", "input": 2.0, "output": 10.0, "cachedRead": 0.1, "cachedWrite": 2.5, "contextWindow": 500000})
    );
    let first = extension.get_inference(json!({"workItemId": "wi_1"})).await;
    assert_eq!(first.unwrap()["model"]["id"], "gpt-6.2-sol");
    let hidden = json!({"workItemId": "wi_1", "model": "hidden"});
    let error = extension.get_inference(hidden).await.unwrap_err();
    assert!(error.message.contains("gpt-6.2-sol, unpriced"));

    let key = given["key"].as_str().unwrap();
    let body = json!({
        "model": "gpt-6.2-sol",
        "input": [{"role": "user", "content": "hi"}, {"type": "function_call", "name": "shell"}],
        "tools": [{"type": "function", "name": "shell"}],
    });
    let answer = extension.call_model(key, &body).await;
    assert_eq!(answer.headers()["content-type"], "text/event-stream");
    assert_eq!(answer.text().await.unwrap(), "data: {}\n\n");
    let (bearer, sent) = extension.openai.model_calls.lock().unwrap()[0].clone();
    assert_eq!(bearer, "Bearer access-1");
    assert_eq!(sent["tools"][0]["type"], "namespace");
    assert_eq!(sent["tools"][0]["tools"], body["tools"]);
    assert_eq!(sent["input"][1]["namespace"], "ducktory");

    for wrong in ["", "wi_1", &key.replace("wi_1", "wi_2")] {
        assert_eq!(extension.call_model(wrong, &body).await.status(), 401);
    }
    extension.matara.lock().unwrap().work_item_ended = true;
    assert_eq!(extension.call_model(key, &body).await.status(), 401);
    assert_eq!(extension.openai.model_calls.lock().unwrap().len(), 1);
}

fn events(events: &[Value]) -> String {
    events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect()
}

impl Extension {
    async fn search(&self, limit: u32) -> Result<Value, RpcError> {
        let matara = self.state.matara().unwrap();
        let search = WebSearch {
            query: "cats".into(),
            limit,
            provider: "chatgpt".into(),
        };
        let found = self.state.clone().search_web(matara, search).await?;
        Ok(json!(found))
    }

    async fn providers(&self) -> Value {
        let matara = self.state.matara().unwrap();
        json!(self.state.clone().list_web_providers(matara).await.unwrap())
    }

    fn openai_answers(&self, status: StatusCode, answer: String) {
        *self.openai.answer.lock().unwrap() = (status, answer);
    }
}

#[tokio::test]
async fn a_search_gives_the_written_text_and_its_sources() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let done = |item: Value| json!({"type": "response.output_item.done", "item": item});
    let cite = |title: &str, url: &str| json!({"type": "url_citation", "title": title, "url": url});
    let consulted = |url: &str| json!({"type": "url", "url": url});
    extension.openai_answers(
        StatusCode::OK,
        events(&[
            done(
                json!({"type": "web_search_call", "action": {"type": "search", "sources": [
                    consulted("https://two.example"),
                    consulted("https://three.example"),
                    {"type": "api", "name": "oai-weather"},
                ]}}),
            ),
            done(json!({"type": "message", "content": [{
                "type": "output_text",
                "text": "Cats purr.",
                "annotations": [
                    cite("One", "https://one.example"),
                    cite("Two", "https://two.example"),
                    cite("One", "https://one.example"),
                ],
            }]})),
            json!({"type": "response.completed", "response": {}}),
        ]),
    );

    let result = |title: &str, url: &str| json!({"title": title, "url": url, "snippet": ""});
    assert_eq!(
        extension.search(5).await.unwrap(),
        json!({
            "answer": "Cats purr.",
            "results": [
                result("One", "https://one.example"),
                result("Two", "https://two.example"),
                result("https://three.example", "https://three.example"),
            ],
        })
    );
    let limited = extension.search(1).await.unwrap();
    assert_eq!(
        limited["results"],
        json!([result("One", "https://one.example")])
    );

    let (bearer, sent) = extension.openai.model_calls.lock().unwrap()[0].clone();
    assert_eq!(bearer, "Bearer access-1");
    assert_eq!(
        sent,
        json!({
            "model": "gpt-6.2-sol",
            "input": [{"role": "user", "content": "cats"}],
            "tools": [{"type": "web_search"}],
            "tool_choice": "required",
            "include": ["web_search_call.action.sources"],
            "store": false,
            "stream": true,
        })
    );
}

#[tokio::test]
async fn a_refused_search_says_what_openai_said() {
    let extension = Extension::connected_to_matara().await;
    extension.sign_in().await;
    let refused = async |status, answer: String| {
        extension.openai_answers(status, answer);
        extension.search(5).await.unwrap_err().message
    };
    let body = json!({"error": {"message": "No web search on this plan."}});
    assert_eq!(
        refused(StatusCode::FORBIDDEN, body.to_string()).await,
        "No web search on this plan."
    );
    assert_eq!(
        refused(StatusCode::BAD_GATEWAY, "Bad access-1 gateway".into()).await,
        "Bad [token] gateway"
    );
    let failed = json!({"type": "response.failed", "response": {"error": {"message": "Usage limit reached."}}});
    assert_eq!(
        refused(StatusCode::OK, events(&[failed])).await,
        "Usage limit reached."
    );
    let error = json!({"type": "error", "message": "Overloaded."});
    assert_eq!(
        refused(StatusCode::OK, events(&[error])).await,
        "Overloaded."
    );
    assert_eq!(
        refused(StatusCode::OK, String::new()).await,
        "OpenAI ended the answer before it was complete."
    );
}

#[tokio::test]
async fn web_search_is_offered_only_while_the_owner_is_signed_in() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(extension.state.initialize()["webProviders"], true);
    assert_eq!(extension.providers().await, json!([]));
    let refused = extension.search(5).await.unwrap_err();
    assert!(refused.message.contains("signed in"));
    assert!(extension.openai.model_calls.lock().unwrap().is_empty());

    extension.sign_in().await;
    assert_eq!(
        extension.providers().await,
        json!([{"name": "chatgpt", "search": true, "fetch": false}])
    );
    extension.sign_out().await;
    assert_eq!(extension.providers().await, json!([]));
}
