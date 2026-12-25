use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use ducktory_extension_sdk::{
    Extension as _, GeneratedMedia, MediaKind, MediaModel, MediaModelPage, MediaModelSearch,
    MediaRequest, RpcError,
};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, Response, redirect::Policy};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Service, State, scenario::Scenario, settings};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
/// `api_test:hidden` in base64.
const BASIC: &str = "Basic YXBpX3Rlc3Q6aGlkZGVu";
const FILE_URL: &str = "https://cdn.cloud.scenario.com/assets/asset_1?Signature=1";

type Answers = VecDeque<(StatusCode, Value)>;

/// A stand-in for Scenario. It gives the answers set for a method and path in turn, and the last
/// one again and again.
#[derive(Clone, Default)]
struct StandIn {
    answers: Arc<Mutex<HashMap<String, Answers>>>,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
}

impl StandIn {
    fn answer_with(&self, request: &str, answers: impl IntoIterator<Item = (StatusCode, Value)>) {
        let answers = answers.into_iter().collect();
        self.answers.lock().unwrap().insert(request.into(), answers);
    }

    fn give(&self, request: &str, answer: Value) {
        self.answer_with(request, [(StatusCode::OK, answer)]);
    }

    fn receive(
        &self,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> (StatusCode, Json<Value>) {
        assert_eq!(headers["authorization"], BASIC);
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        let mut requests = self.requests.lock().unwrap();
        requests.push((format!("{method} {uri}"), body.clone()));
        let mut answers = self.answers.lock().unwrap();
        // The public list has a path in common with the private one.
        let of = match uri.query() {
            Some(query) if query.starts_with("privacy=public") => "?public",
            _ if body["public"] == true => "?public",
            _ => "",
        };
        let Some(answers) = answers.get_mut(&format!("{method} {}{of}", uri.path())) else {
            let unknown = json!({"reason": format!("{} not found", uri.path())});
            return (StatusCode::NOT_FOUND, Json(unknown));
        };
        let answer = match answers.len() {
            1 => answers[0].clone(),
            _ => answers.pop_front().unwrap(),
        };
        (answer.0, Json(answer.1))
    }

    /// The bodies of what was sent to start a job.
    fn started(&self) -> Vec<(String, Value)> {
        let requests = self.requests.lock().unwrap();
        let started = requests.iter().filter(|(line, _)| !line.starts_with("GET"));
        started.cloned().collect()
    }
}

#[derive(Default)]
struct Kept {
    storage: BTreeMap<String, Value>,
    files: Vec<Value>,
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
            "file/write" => {
                self.files.push(params.clone());
                json!({})
            }
            other => panic!("unexpected {other}"),
        };
        json!({"jsonrpc": "2.0", "id": request["id"], "result": result})
    }
}

struct Extension {
    scenario: StandIn,
    state: State,
    address: String,
    introduction: Value,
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
        let stand_in = StandIn::default();
        stand_in.give("GET /v1/models", json!({"models": []}));
        stand_in.give("GET /v1/projects", json!({"projects": [{"name": "Ducks"}]}));
        let receives = stand_in.clone();
        let router = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| async move {
                receives.receive(method, uri, headers, body)
            },
        );
        let api = format!("http://{}/v1", serve(router).await);
        let scenario = Scenario::new(&api, Duration::from_millis(5)).unwrap();
        let state = Arc::new(Service::new(EXTENSION_KEY.into(), scenario));
        let address = serve(crate::router(state.clone(), settings::routes())).await;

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
            scenario: stand_in,
            state,
            address,
            introduction: answer["result"].clone(),
            matara,
        }
    }

    async fn with_key() -> Self {
        let extension = Self::connected_to_matara().await;
        assert_eq!(extension.add_key("owner").await.status(), 303);
        extension
    }

    async fn get(&self, path: &str, role: &str) -> Response {
        let request = client().get(format!("http://{}{path}", self.address));
        send(request, role).await
    }

    async fn add_key(&self, role: &str) -> Response {
        let request = client()
            .post(format!("http://{}/connect", self.address))
            .header("content-type", "application/x-www-form-urlencoded")
            .body("key=+api_test%0A&secret=hidden+");
        send(request, role).await
    }

    async fn card(&self) -> String {
        self.get("/settings", "owner").await.text().await.unwrap()
    }

    fn stored(&self) -> Option<Value> {
        self.matara.lock().unwrap().storage.get("api_key").cloned()
    }

    fn written(&self) -> Vec<Value> {
        self.matara.lock().unwrap().files.clone()
    }

    async fn list(&self, kind: Option<MediaKind>) -> Result<Vec<MediaModel>, RpcError> {
        Ok(self.search(kind, None, None).await?.models)
    }

    async fn search(
        &self,
        kind: Option<MediaKind>,
        query: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<MediaModelPage, RpcError> {
        let search = MediaModelSearch {
            kind,
            query: query.map(Into::into),
            cursor: cursor.map(Into::into),
        };
        let matara = self.state.matara().unwrap();
        self.state.clone().search_media_models(matara, search).await
    }

    async fn schema(&self, model: &str) -> Result<Value, RpcError> {
        let matara = self.state.matara().unwrap();
        let details = self.state.clone().get_media_model(matara, model.into());
        Ok(details.await?.input_schema)
    }

    async fn generate(&self, model: &str, input: Value) -> Result<GeneratedMedia, RpcError> {
        let request: MediaRequest = serde_json::from_value(json!({
            "workbenchId": "wb_1", "model": model, "input": input, "folder": "generated/7k2m",
        }))
        .unwrap();
        let matara = self.state.matara().unwrap();
        self.state.clone().generate_media(matara, request).await
    }

    fn offer(&self, model: Value) {
        let path = format!("GET /v1/models/{}", model["id"].as_str().unwrap());
        self.scenario.give(&path, json!({"model": model}));
    }

    fn will_make(&self, request: &str, assets: &[(&str, &str)]) {
        let started = json!({"job": {"jobId": "job_1", "status": "queued"}});
        self.scenario.give(request, started);
        let ids: Vec<_> = assets.iter().map(|(id, _)| id).collect();
        self.scenario.answer_with(
            "GET /v1/jobs/job_1",
            [
                (StatusCode::OK, json!({"job": {"status": "in-progress"}})),
                (StatusCode::BAD_GATEWAY, json!({})),
                (
                    StatusCode::OK,
                    json!({"job": {
                        "jobId": "job_1",
                        "status": "success",
                        "billing": {"cuCost": 6},
                        "metadata": {"assetIds": ids, "input": {"seed": 7}, "flow": [{"id": "step"}]},
                    }}),
                ),
            ],
        );
        for (id, media_type) in assets {
            let asset = json!({"id": id, "url": FILE_URL, "mimeType": media_type});
            let path = format!("GET /v1/assets/{id}");
            self.scenario.give(&path, json!({"asset": asset}));
        }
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

/// A public model as Scenario describes one.
fn image_model() -> Value {
    json!({
        "id": "model_image", "name": "Image 1", "type": "custom", "capabilities": ["txt2img", "img2img"],
        "shortDescription": "Images from text.",
        "inputs": [
            {"name": "modelId", "type": "model", "modelTypes": ["flux.1-lora"], "default": ""},
            {"name": "loras", "type": "model_array", "modelTypes": ["flux.1-lora"], "maxLength": 6},
            {"name": "lorasScale", "type": "number_array", "min": 0, "max": 2, "step": 0.05},
            {"name": "prompt", "type": "string", "maxLength": 2048, "required": {"always": true},
             "description": "What to make.", "label": "Prompt", "costImpact": false},
            {"name": "quality", "type": "string", "allowedValues": ["low", "high"], "default": "low"},
            {"name": "maps", "type": "string_array", "allowedValues": ["normal", "height"], "maxLength": 2},
            {"name": "image", "type": "file", "kind": "image", "description": "The image to edit.",
             "required": {"ifDefined": {"mask": {"message": "A mask needs an image."}}}},
            {"name": "references", "type": "file_array", "kind": "image", "maxLength": 9},
            {"name": "transparent", "type": "boolean"},
            {"name": "boxes", "type": "inputs_array", "maxLength": 3, "inputs": [
                {"name": "x", "type": "number", "min": 0, "max": 1, "required": {"always": true}},
            ]},
            {"name": "extra", "type": "cel_data"},
        ],
    })
}

fn trained_model() -> Value {
    json!({
        "id": "model_ours", "name": "Our ducks", "type": "flux.1-lora", "capabilities": ["txt2img"],
        "parameters": {"conceptPrompt": "a daiton duck"},
    })
}

#[tokio::test]
async fn it_introduces_itself_to_matara() {
    let extension = Extension::connected_to_matara().await;
    assert_eq!(
        extension.introduction,
        json!({
            "protocolVersion": 1,
            "hooks": [],
            "title": "Scenario",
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
    assert_eq!(extension.add_key("admin").await.status(), 403);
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
    let page = page.text().await.unwrap();
    assert!(page.contains("name=\"key\"") && page.contains("name=\"secret\""));

    let answer = extension.add_key("owner").await;
    assert_eq!(answer.headers()["location"], "/settings");
    assert_eq!(
        extension.stored().unwrap(),
        json!({"value": {"key": "api_test", "secret": "hidden"}, "secret": true})
    );
    let remove = format!("/remove/{}", extension.state.remove_secret);
    assert_eq!(
        extension.card().await,
        format!(
            "<stack><text>Connected to the project Ducks</text><button-link href=\"{remove}\">Remove key</button-link></stack>"
        )
    );
    let several = json!({"projects": [{"name": "Ducks"}, {"name": "Geese"}]});
    extension.scenario.give("GET /v1/projects", several);
    assert!(extension.card().await.contains("<text>Connected</text>"));

    let forged = extension.get("/remove/forged", "owner").await;
    assert_eq!(forged.status(), 403);
    assert!(extension.stored().is_some());
    let answer = extension.get(&remove, "owner").await;
    assert_eq!(answer.headers()["location"], "/settings");
    assert_eq!(extension.stored(), None);
}

#[tokio::test]
async fn a_key_scenario_does_not_confirm_is_not_stored_or_shown() {
    let extension = Extension::connected_to_matara().await;
    for (status, answer, expected, message) in [
        (
            StatusCode::FORBIDDEN,
            json!({"reason": "Given APIKey does not exists"}),
            422,
            "Scenario does not accept this API key: Given APIKey does not exists",
        ),
        (
            StatusCode::FORBIDDEN,
            json!({"reason": "The secret hidden is wrong"}),
            422,
            "Scenario does not accept this API key: no reason given",
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({}),
            502,
            "Scenario did not complete the request. Try again later.",
        ),
    ] {
        let models = "GET /v1/models";
        extension.scenario.answer_with(models, [(status, answer)]);
        let answer = extension.add_key("owner").await;
        assert_eq!(answer.status(), expected);
        let page = answer.text().await.unwrap();
        assert!(page.contains(message), "{page}");
        assert!(!page.contains("api_test") && !page.contains("hidden"));
        assert_eq!(extension.stored(), None);
    }
}

#[tokio::test]
async fn the_card_says_when_scenario_no_longer_accepts_the_key() {
    let extension = Extension::with_key().await;
    let refusal = (StatusCode::FORBIDDEN, json!({"reason": "Gone"}));
    for request in ["GET /v1/models", "GET /v1/projects"] {
        extension.scenario.answer_with(request, [refusal.clone()]);
    }
    let card = extension.card().await;
    assert!(card.contains("Scenario no longer accepts the API key."));
    assert!(card.contains("Add API key") && card.contains("Remove key"));

    let unavailable = (StatusCode::BAD_GATEWAY, json!({}));
    extension
        .scenario
        .answer_with("GET /v1/models", [unavailable]);
    assert!(extension.card().await.contains("<text>Connected</text>"));
}

#[tokio::test]
async fn an_agent_finds_the_accounts_own_models_first() {
    let extension = Extension::with_key().await;
    let second = json!({"id": "model_voice", "name": "Ann", "type": "elevenlabs-voice"});
    extension.scenario.answer_with(
        "GET /v1/models",
        [
            (
                StatusCode::OK,
                json!({"models": [trained_model()], "nextPaginationToken": "a/b"}),
            ),
            (StatusCode::OK, json!({"models": [second]})),
        ],
    );
    let workflow = json!({"id": "wflow_1", "name": "Icons", "shortDescription": "", "description": "Makes icons.", "outputAssetKinds": ["image"]});
    let workflows = json!({"workflows": [workflow]});
    extension.scenario.give("GET /v1/workflows", workflows);
    let video = json!({"id": "model_video", "name": "Video 1", "capabilities": ["txt2video"]});
    let mesh = json!({"id": "model_mesh", "name": "Mesh 1", "capabilities": ["img23d", "3d23d"]});
    let featured = json!({"models": [image_model(), video, mesh]});
    extension.scenario.give("GET /v1/models?public", featured);

    let models = json!(extension.list(None).await.unwrap());
    assert_eq!(
        models,
        json!([
            {"name": "model_ours", "kind": "image", "description": "Our ducks. The account's own model. Its concept prompt is \"a daiton duck\"."},
            {"name": "model_voice", "kind": "audio", "description": "Ann. The account's own model."},
            {"name": "wflow_1", "kind": "image", "description": "Icons. The account's own workflow. Makes icons."},
            {"name": "model_image", "kind": "image", "description": "Image 1. Images from text."},
            {"name": "model_video", "kind": "video", "description": "Video 1."},
            {"name": "model_mesh", "kind": "3d", "description": "Mesh 1."},
        ])
    );
    let next = "GET /v1/models?privacy=private&status=trained&pageSize=500&paginationToken=a%2Fb";
    let requests = extension.scenario.requests.lock().unwrap().clone();
    assert!(requests.iter().any(|(line, _)| line == next));
    let videos = extension.list(Some(MediaKind::Video)).await.unwrap();
    assert_eq!(videos.len(), 1);
}

#[tokio::test]
async fn an_agent_pages_through_every_other_public_model() {
    let extension = Extension::with_key().await;
    let featured = json!({"models": [image_model()]});
    extension.scenario.give("GET /v1/models?public", featured);
    let first = extension.search(None, None, None).await.unwrap();
    let cursor = first.next_cursor.unwrap();

    let sound =
        json!({"id": "model_dub", "name": "Dub", "capabilities": ["audio2video", "video2audio"]});
    let mut featured = image_model();
    featured["tags"] = json!(["sc:featured"]);
    let hits = json!([featured, sound]);
    extension.scenario.answer_with(
        "POST /v1/search/models?public",
        [
            (StatusCode::OK, json!({"hits": hits, "totalPages": 2})),
            (StatusCode::OK, json!({"hits": [], "totalPages": 2})),
        ],
    );
    let kind = Some(MediaKind::Audio);
    let page = extension.search(kind, None, Some(&cursor)).await.unwrap();
    assert_eq!(
        json!(page),
        json!({"models": [{"name": "model_dub", "kind": "audio", "description": "Dub."}], "nextCursor": "2"})
    );
    let last = extension.search(kind, None, Some("2")).await.unwrap();
    assert_eq!(last.next_cursor, None);
    let searches = extension.scenario.started();
    assert_eq!(
        searches[0].1,
        json!({
            "public": true, "excludeLegacy": true, "page": 1, "hitsPerPage": 50,
            "filter": "capabilities = txt2audio OR capabilities = video2audio OR capabilities = audio2audio OR type = elevenlabs-voice",
        })
    );
    assert_eq!(searches[1].1["page"], 2);

    let unknown = extension.search(None, None, Some("later")).await;
    assert_eq!(
        unknown.unwrap_err().message,
        "There is no page with the cursor later."
    );
}

#[tokio::test]
async fn a_query_finds_the_accounts_own_and_scenarios_models() {
    let extension = Extension::with_key().await;
    let other = json!({"id": "model_other", "name": "Geese", "type": "flux.1-lora", "capabilities": ["txt2img"]});
    let trained = json!({"models": [other, trained_model()]});
    extension.scenario.give("GET /v1/models", trained);
    let hits = json!({"hits": [{"id": "model_ours"}, {"id": "model_training"}], "totalPages": 1});
    extension.scenario.give("POST /v1/search/models", hits);
    let mut private = trained_model();
    private["privacy"] = "private".into();
    let hits = json!({"hits": [private, image_model()], "totalPages": 3});
    extension
        .scenario
        .give("POST /v1/search/models?public", hits);

    let kind = Some(MediaKind::Image);
    let page = extension.search(kind, Some("duck "), None).await.unwrap();
    let names: Vec<_> = page.models.iter().map(|model| &model.name).collect();
    assert_eq!(names, ["model_ours", "model_image"]);
    assert!(page.models[0].description.contains("a daiton duck"));
    assert_eq!(page.next_cursor.as_deref(), Some("2"));
    let searches = extension.scenario.started();
    assert_eq!(searches.len(), 3);
    assert!(searches.iter().all(|(_, search)| search["query"] == "duck"));
}

#[tokio::test]
async fn a_key_that_may_not_read_workflows_still_lists_models() {
    let extension = Extension::with_key().await;
    let featured = json!({"models": [image_model()]});
    extension.scenario.give("GET /v1/models?public", featured);
    let refusal = (StatusCode::FORBIDDEN, json!({"reason": "Not allowed"}));
    extension
        .scenario
        .answer_with("GET /v1/workflows", [refusal]);
    assert_eq!(extension.list(None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_models_inputs_become_a_json_schema() {
    let extension = Extension::with_key().await;
    extension.offer(image_model());
    let file = "A Scenario asset id or a data URL.";
    assert_eq!(
        extension.schema("model_image").await.unwrap(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["prompt"],
            "properties": {
                "modelId": {"type": "string", "modelTypes": ["flux.1-lora"], "default": ""},
                "loras": {"type": "array", "items": {"type": "string"}, "maxItems": 6, "modelTypes": ["flux.1-lora"]},
                "lorasScale": {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 2}, "step": 0.05},
                "prompt": {"type": "string", "maxLength": 2048, "description": "What to make."},
                "quality": {"type": "string", "enum": ["low", "high"], "default": "low"},
                "maps": {"type": "array", "items": {"type": "string", "enum": ["normal", "height"]}, "maxItems": 2},
                "image": {
                    "type": "string", "kind": "image", "description": format!("The image to edit. {file}"),
                    "requiredWhen": {"ifDefined": {"mask": {"message": "A mask needs an image."}}},
                },
                "references": {"type": "array", "items": {"type": "string", "description": file}, "maxItems": 9, "kind": "image"},
                "transparent": {"type": "boolean"},
                "boxes": {"type": "array", "maxItems": 3, "items": {
                    "type": "object", "additionalProperties": false, "required": ["x"],
                    "properties": {"x": {"type": "number", "minimum": 0, "maximum": 1}},
                }},
                "extra": {},
            },
        })
    );
    let unknown = extension.schema("model_duck").await.unwrap_err();
    assert_eq!(
        unknown.message,
        "Scenario refused (404 Not Found): /v1/models/model_duck not found"
    );
}

#[tokio::test]
async fn every_file_of_a_job_goes_into_the_workbench() {
    let extension = Extension::with_key().await;
    extension.offer(image_model());
    let request = "POST /v1/generate/custom/model_image";
    extension.will_make(
        request,
        &[("asset_1", "image/jpeg"), ("asset_2", "model/gltf-binary")],
    );
    let input = json!({"prompt": "A duck", "quality": "high"});
    let made = extension.generate("model_image", input.clone()).await;
    assert_eq!(
        json!(made.unwrap()),
        json!({
            "files": [
                {"path": "generated/7k2m/asset_1.jpg", "mediaType": "image/jpeg"},
                {"path": "generated/7k2m/asset_2.glb", "mediaType": "model/gltf-binary"},
            ],
            "data": {
                "jobId": "job_1",
                "billing": {"cuCost": 6},
                "metadata": {"assetIds": ["asset_1", "asset_2"], "input": {"seed": 7}},
            },
        })
    );
    assert_eq!(extension.scenario.started(), [(request.into(), input)]);
    assert_eq!(
        extension.written()[0],
        json!({"workbenchId": "wb_1", "path": "generated/7k2m/asset_1.jpg", "from": FILE_URL})
    );
    assert_eq!(extension.written().len(), 2);
}

#[tokio::test]
async fn a_trained_model_runs_through_its_base() {
    let extension = Extension::with_key().await;
    extension.offer(trained_model());
    let mut base = image_model();
    base["id"] = json!("model_bfl-flux-1-dev");
    extension.offer(base.clone());
    let schema = extension.schema("model_ours").await.unwrap();
    assert!(schema["properties"]["modelId"].is_null());
    assert!(schema["properties"]["lorasScale"].is_object());

    let request = "POST /v1/generate/custom/model_bfl-flux-1-dev";
    extension.will_make(request, &[("asset_1", "image/png")]);
    let input = json!({"prompt": "A duck"});
    let made = extension.generate("model_ours", input.clone()).await;
    assert_eq!(made.unwrap().files.len(), 1);
    // A base that takes trained models in a list only.
    base["inputs"].as_array_mut().unwrap().remove(0);
    extension.offer(base);
    extension.generate("model_ours", input).await.unwrap();
    assert_eq!(
        extension.scenario.started(),
        [
            (
                request.into(),
                json!({"prompt": "A duck", "modelId": "model_ours"})
            ),
            (
                request.into(),
                json!({"prompt": "A duck", "loras": ["model_ours"]})
            ),
        ]
    );

    let mut unknown = trained_model();
    unknown["type"] = json!("duck-lora");
    extension.offer(unknown);
    assert_eq!(
        extension.schema("model_ours").await.unwrap_err().message,
        "Scenario does not say what model_ours takes. It is a model of the type duck-lora."
    );
}

#[tokio::test]
async fn a_workflow_runs_like_a_model() {
    let extension = Extension::with_key().await;
    let inputs = json!([{"name": "image", "type": "file", "required": {"always": true}}]);
    let workflow = json!({"workflow": {"id": "wflow_1", "inputs": inputs}});
    extension
        .scenario
        .give("GET /v1/workflows/wflow_1", workflow);
    let schema = extension.schema("wflow_1").await.unwrap();
    assert_eq!(schema["required"], json!(["image"]));

    let request = "PUT /v1/workflows/wflow_1/run";
    extension.will_make(request, &[("asset_2", "image/png")]);
    let input = json!({"image": "asset_1"});
    let made = extension.generate("wflow_1", input.clone()).await.unwrap();
    assert_eq!(made.files[0].path, "generated/7k2m/asset_2.png");
    assert_eq!(extension.scenario.started(), [(request.into(), input)]);
}

#[tokio::test]
async fn an_agent_reads_why_there_is_no_file() {
    let extension = Extension::connected_to_matara().await;
    let failure = async || {
        let made = extension.generate("model_image", json!({"prompt": "A duck"}));
        made.await.unwrap_err().message
    };
    let unconnected = "Scenario is not connected. An Owner adds an API key on the Settings page.";
    assert_eq!(failure().await, unconnected);
    assert_eq!(extension.list(None).await.unwrap_err().message, unconnected);

    extension.add_key("owner").await;
    extension.offer(image_model());
    let request = "POST /v1/generate/custom/model_image";
    let refusal = (
        StatusCode::BAD_REQUEST,
        json!({"reason": "Not enough credits"}),
    );
    extension.scenario.answer_with(request, [refusal]);
    assert_eq!(
        failure().await,
        "Scenario refused (400 Bad Request): Not enough credits"
    );
    assert_eq!(extension.scenario.started().len(), 1);

    extension.will_make(request, &[]);
    assert_eq!(failure().await, "Scenario's job made no file.");
    for (job, message) in [
        (
            json!({"status": "failure", "metadata": {"error": "Unsafe prompt"}}),
            "Scenario's job job_1 ended with failure: Unsafe prompt",
        ),
        (
            json!({"status": "canceled"}),
            "Scenario's job job_1 ended with canceled: no reason given",
        ),
    ] {
        let job = json!({"job": job});
        extension.scenario.give("GET /v1/jobs/job_1", job);
        assert_eq!(failure().await, message);
    }
    assert!(extension.written().is_empty());
}
