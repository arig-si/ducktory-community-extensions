use ducktory_extension_sdk::{
    GeneratedMedia, Matara, MediaFile, MediaKind, MediaModel, MediaModelDetails, MediaModelPage,
    MediaModelSearch, MediaRequest, RpcError,
};
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::{
    scenario::{ApiKey, Scenario},
    schema,
};

/// The model that runs trained models of a type. Scenario runs none of them by itself, and only
/// its documentation says which model does.
const BASES: [(&str, &str); 25] = [
    (VOICE, "model_elevenlabs-tts-v4"),
    ("flux.1-lora", "model_bfl-flux-1-dev"),
    ("flux.1-composition", "model_bfl-flux-1-dev"),
    ("flux.1-kontext-lora", "model_flux-kontext-editing"),
    ("flux.2-dev-lora", "model_bfl-flux-2-dev"),
    ("flux.2-dev-edit-lora", "model_bfl-flux-2-dev"),
    ("flux.2-klein-4b-lora", "model_bfl-flux-2-klein-4b"),
    ("flux.2-klein-4b-edit-lora", "model_bfl-flux-2-klein-4b"),
    ("flux.2-klein-9b-lora", "model_bfl-flux-2-klein-9b"),
    ("flux.2-klein-9b-edit-lora", "model_bfl-flux-2-klein-9b"),
    (
        "flux.2-klein-base-4b-lora",
        "model_bfl-flux-2-klein-4b-base",
    ),
    (
        "flux.2-klein-base-4b-edit-lora",
        "model_bfl-flux-2-klein-4b-base",
    ),
    (
        "flux.2-klein-base-9b-lora",
        "model_bfl-flux-2-klein-9b-base",
    ),
    (
        "flux.2-klein-base-9b-edit-lora",
        "model_bfl-flux-2-klein-9b-base",
    ),
    ("minimax-h3-lora", "model_minimax-h3-lora"),
    ("minimax-h3-int8-lora", "model_minimax-h3-lora"),
    ("minimax-h3-ref-lora", "model_minimax-h3-ref-lora"),
    ("qwen-image-lora", "model_qwen-image"),
    ("qwen-image-2512-lora", "model_qwen-image-2512"),
    ("qwen-image-edit-lora", "model_qwen-image-edit"),
    ("qwen-image-edit-2509-lora", "model_qwen-image-edit-2509"),
    ("qwen-image-edit-2511-lora", "model_qwen-image-edit-2511"),
    ("zimage-lora", "model_z-image"),
    ("zimage-turbo-lora", "model_z-image-turbo"),
    ("zimage-de-turbo-lora", "model_z-image-turbo"),
];
/// The type of an account's own voice, which has no capabilities.
const VOICE: &str = "elevenlabs-voice";
/// The tag of the public models Scenario features.
const FEATURED: &str = "sc:featured";
const PAGE_SIZE: u64 = 50;
const WORKFLOW: &str = "wflow_";
const RETURNS: &str = "The files Scenario made, each named after its asset id. `data` is Scenario's job, with the asset ids, the input it used and the Creative Units it cost. An asset id works as a file in another input, with any of Scenario's models.";

/// What `generate` sends to Scenario for a media model.
pub(crate) struct Runnable {
    method: Method,
    path: Vec<String>,
    inputs: Vec<Value>,
    /// The input that names a trained model to the model that runs it.
    trained: Option<(String, Value)>,
}

impl Runnable {
    pub fn details(&self) -> MediaModelDetails {
        MediaModelDetails {
            input_schema: schema::of(&self.inputs),
            returns: RETURNS.into(),
        }
    }
}

/// Without a query, the first page has the account's own models and workflows and the public models
/// Scenario features, and the next ones have its other public models. With a query, each page has
/// what Scenario's own search finds, the account's own first.
pub(crate) async fn search(
    scenario: &Scenario,
    key: &ApiKey,
    search: MediaModelSearch,
) -> Result<MediaModelPage, RpcError> {
    let kind = search.kind;
    let page = match &search.cursor {
        Some(cursor) => cursor.parse().map_err(|_| {
            RpcError::invalid_params(format!("There is no page with the cursor {cursor}."))
        })?,
        None => 1,
    };
    match search.query.as_deref().map(str::trim) {
        Some(query) if !query.is_empty() => matching(scenario, key, kind, query, page).await,
        _ if search.cursor.is_none() => {
            let featured = [("privacy", "public"), ("tags", FEATURED)];
            let (own, featured) = tokio::join!(
                Own::of(scenario, key),
                scenario.all(key, "models", &featured),
            );
            let (own, featured) = (own?, featured?);
            let public = featured.iter().filter_map(|model| public(model, kind));
            Ok(MediaModelPage {
                models: own.entries(kind).chain(public).collect(),
                next_cursor: Some("1".into()),
            })
        }
        _ => {
            let filter = kind.map_or("privacy = public".into(), makes);
            let body = json!({"public": true, "filter": filter});
            let (models, more) = found(scenario, key, "models", body, page).await?;
            let featured = |model: &Value| {
                let tags = model["tags"].as_array();
                tags.is_some_and(|tags| tags.iter().any(|tag| tag == FEATURED))
            };
            let models = models.iter().filter(|model| !featured(model));
            Ok(MediaModelPage {
                models: models.filter_map(|model| public(model, kind)).collect(),
                next_cursor: more.then(|| (page + 1).to_string()),
            })
        }
    }
}

async fn matching(
    scenario: &Scenario,
    key: &ApiKey,
    kind: Option<MediaKind>,
    query: &str,
    page: u64,
) -> Result<MediaModelPage, RpcError> {
    let mut models = json!({"query": query});
    if let Some(kind) = kind {
        models["filter"] = makes(kind).into();
    }
    let mut public_models = models.clone();
    public_models["public"] = true.into();
    let (own, trained, workflows, others) = tokio::join!(
        Own::of(scenario, key),
        found(scenario, key, "models", models, page),
        found(scenario, key, "workflows", json!({"query": query}), page),
        found(scenario, key, "models", public_models, page),
    );
    let (own, (trained, more_trained), (others, more_others)) = (own?, trained?, others?);
    let (workflows, more_workflows) = workflows.unwrap_or_default();
    // What the search finds says too little about the account's own ones.
    let found = trained.iter().chain(&workflows);
    let own = found.filter_map(|found| {
        let mut entries = own.entries(kind);
        entries.find(|entry| found["id"] == entry.name.as_str())
    });
    let others = others.iter().filter_map(|model| public(model, kind));
    Ok(MediaModelPage {
        models: own.chain(others).collect(),
        next_cursor: (more_trained || more_workflows || more_others)
            .then(|| (page + 1).to_string()),
    })
}

/// A page of what Scenario's search finds, and whether there is a next one.
async fn found(
    scenario: &Scenario,
    key: &ApiKey,
    among: &str,
    mut search: Value,
    page: u64,
) -> Result<(Vec<Value>, bool), RpcError> {
    search["page"] = page.into();
    search["hitsPerPage"] = PAGE_SIZE.into();
    if among == "models" {
        search["excludeLegacy"] = true.into();
    }
    let mut answer = scenario.search(key, among, &search).await?;
    let more = answer["totalPages"].as_u64().is_some_and(|all| page < all);
    match answer["hits"].take() {
        Value::Array(hits) => Ok((hits, more)),
        _ => Err(RpcError::internal("Scenario's answer could not be read.")),
    }
}

/// The filter of Scenario's search for the models that make a kind.
fn makes(kind: MediaKind) -> String {
    let capabilities: &[&str] = match kind {
        MediaKind::Image => &[
            "txt2img",
            "img2img",
            "video2img",
            "controlnet",
            "inpaint",
            "outpaint",
            "reference",
        ],
        MediaKind::Video => &["txt2video", "img2video", "video2video", "audio2video"],
        MediaKind::Audio => &["txt2audio", "video2audio", "audio2audio"],
        MediaKind::ThreeD => &["txt23d", "img23d", "video23d", "3d23d"],
    };
    let mut any: Vec<_> = capabilities
        .iter()
        .map(|capability| format!("capabilities = {capability}"))
        .collect();
    if kind == MediaKind::Audio {
        any.push(format!("type = {VOICE}"));
    }
    any.join(" OR ")
}

/// The account's own trained models and its workflows that are ready to run.
struct Own {
    trained: Vec<Value>,
    workflows: Vec<Value>,
}

impl Own {
    async fn of(scenario: &Scenario, key: &ApiKey) -> Result<Self, RpcError> {
        let trained = [
            ("privacy", "private"),
            ("status", "trained"),
            ("pageSize", "500"),
        ];
        let ready = [
            ("privacy", "private"),
            ("status", "ready"),
            ("full", "false"),
            ("pageSize", "100"),
        ];
        let (trained, workflows) = tokio::join!(
            scenario.all(key, "models", &trained),
            scenario.all(key, "workflows", &ready),
        );
        Ok(Self {
            trained: trained?,
            // A key can be one that may not read workflows.
            workflows: workflows.unwrap_or_default(),
        })
    }

    fn entries(&self, kind: Option<MediaKind>) -> impl Iterator<Item = MediaModel> {
        let trained = self.trained.iter().filter_map(move |model| {
            entry(model, model_kind(model, kind)?, "The account's own model.")
        });
        let workflows = self.workflows.iter().filter_map(move |workflow| {
            let kind = workflow_kind(workflow, kind)?;
            entry(workflow, kind, "The account's own workflow.")
        });
        trained.chain(workflows)
    }
}

fn public(model: &Value, kind: Option<MediaKind>) -> Option<MediaModel> {
    if model["privacy"] == "private" {
        return None;
    }
    entry(model, model_kind(model, kind)?, "")
}

fn entry(model: &Value, kind: MediaKind, origin: &str) -> Option<MediaModel> {
    let name = model["id"].as_str()?;
    let about = [&model["shortDescription"], &model["description"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|about| !about.is_empty());
    // The words that call up what the model was trained on.
    let concept = model["parameters"]["conceptPrompt"]
        .as_str()
        .filter(|concept| !concept.is_empty())
        .map(|concept| format!("Its concept prompt is \"{concept}\"."));
    let title = format!("{}.", model["name"].as_str().unwrap_or(name));
    let words = [title.as_str(), origin, about.unwrap_or_default()];
    let description: Vec<_> = words
        .into_iter()
        .chain(concept.as_deref())
        .filter(|words| !words.is_empty())
        .collect();
    Some(MediaModel {
        name: name.into(),
        kind,
        description: description.join(" "),
    })
}

/// What the model makes, from capabilities such as `txt2img` and `inpaint`: the wanted kind if that
/// is one of them. `None` for what Matara has no kind for, such as text.
fn model_kind(model: &Value, wanted: Option<MediaKind>) -> Option<MediaKind> {
    let voice = (model["type"] == VOICE).then_some(MediaKind::Audio);
    let capabilities = model["capabilities"].as_array().into_iter().flatten();
    let made = capabilities.filter_map(Value::as_str).filter_map(|makes| {
        let makes = makes.split_once('2').map_or("img", |(_, makes)| makes);
        media_kind(makes.split('_').next()?)
    });
    one_of(voice.into_iter().chain(made), wanted)
}

fn workflow_kind(workflow: &Value, wanted: Option<MediaKind>) -> Option<MediaKind> {
    let makes = workflow["outputAssetKinds"].as_array()?.iter();
    one_of(
        makes.filter_map(Value::as_str).filter_map(media_kind),
        wanted,
    )
}

fn one_of(
    mut kinds: impl Iterator<Item = MediaKind>,
    wanted: Option<MediaKind>,
) -> Option<MediaKind> {
    kinds.find(|kind| wanted.is_none_or(|wanted| wanted == *kind))
}

fn media_kind(name: &str) -> Option<MediaKind> {
    match name {
        "img" | "image" => Some(MediaKind::Image),
        "video" => Some(MediaKind::Video),
        "audio" => Some(MediaKind::Audio),
        "3d" => Some(MediaKind::ThreeD),
        _ => None,
    }
}

pub(crate) async fn find(
    scenario: &Scenario,
    key: &ApiKey,
    name: &str,
) -> Result<Runnable, RpcError> {
    if name.starts_with(WORKFLOW) {
        let mut answer = scenario.get(key, &["workflows", name], &[]).await?;
        return Ok(Runnable {
            method: Method::PUT,
            path: ["workflows", name, "run"].map(Into::into).into(),
            inputs: inputs(&mut answer["workflow"]).unwrap_or_default(),
            trained: None,
        });
    }
    let mut model = scenario.get(key, &["models", name], &[]).await?["model"].take();
    if let Some(inputs) = inputs(&mut model) {
        return Ok(custom(name, inputs, None));
    }

    let kind = model["type"].as_str().unwrap_or_default();
    let unknown = || {
        RpcError::internal(format!(
            "Scenario does not say what {name} takes. It is a model of the type {kind}."
        ))
    };
    let (_, base) = BASES
        .iter()
        .find(|(trained, _)| *trained == kind)
        .ok_or_else(unknown)?;
    let mut model = scenario.get(key, &["models", base], &[]).await?["model"].take();
    let mut inputs = inputs(&mut model).ok_or_else(unknown)?;
    let takes = |of: &str| {
        inputs.iter().position(|input| {
            let types = input["modelTypes"].as_array();
            input["type"] == of && types.is_some_and(|types| types.iter().any(|one| one == kind))
        })
    };
    let (slot, value) = match (takes("model"), takes("model_array")) {
        (Some(slot), _) => (slot, json!(name)),
        (None, Some(slot)) => (slot, json!([name])),
        (None, None) => return Err(unknown()),
    };
    let slot = inputs.remove(slot);
    let slot = slot["name"].as_str().ok_or_else(unknown)?;
    Ok(custom(base, inputs, Some((slot.into(), value))))
}

fn custom(model: &str, inputs: Vec<Value>, trained: Option<(String, Value)>) -> Runnable {
    Runnable {
        method: Method::POST,
        path: ["generate", "custom", model].map(Into::into).into(),
        inputs,
        trained,
    }
}

fn inputs(model: &mut Value) -> Option<Vec<Value>> {
    match model["inputs"].take() {
        Value::Array(inputs) => Some(inputs),
        _ => None,
    }
}

pub(crate) async fn generate(
    scenario: &Scenario,
    key: &ApiKey,
    matara: &Matara,
    request: MediaRequest,
) -> Result<GeneratedMedia, RpcError> {
    let model = find(scenario, key, &request.model).await?;
    let mut input = request.input;
    if let Some((slot, value)) = model.trained {
        input[slot] = value;
    }
    let path: Vec<_> = model.path.iter().map(String::as_str).collect();
    let mut job = scenario.run(key, model.method, &path, &input).await?;

    let assets = job["metadata"]["assetIds"].as_array();
    let assets: Vec<_> = assets
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if assets.is_empty() {
        return Err(RpcError::internal("Scenario's job made no file."));
    }
    let mut files = Vec::new();
    for id in assets {
        // Without `originalAssets` Scenario may hand over a converted copy.
        let original = [("originalAssets", "true")];
        let answer = scenario.get(key, &["assets", id], &original).await?;
        let asset = &answer["asset"];
        let (Some(url), Some(media_type)) = (asset["url"].as_str(), asset["mimeType"].as_str())
        else {
            return Err(RpcError::internal(format!(
                "Scenario did not say where the asset {id} is."
            )));
        };
        let path = format!("{}/{id}.{}", request.folder, extension(media_type));
        matara.write_file(&request.workbench_id, &path, url).await?;
        files.push(MediaFile {
            path,
            media_type: media_type.into(),
        });
    }

    let mut data = Map::new();
    for name in ["jobId", "billing", "metadata"] {
        data.insert(name.into(), job[name].take());
    }
    if let Some(metadata) = data["metadata"].as_object_mut() {
        // Every step of a workflow, with the address of everything it made.
        metadata.remove("flow");
    }
    Ok(GeneratedMedia { files, data })
}

fn extension(media_type: &str) -> &str {
    match media_type {
        "image/jpeg" => "jpg",
        "image/svg+xml" => "svg",
        "audio/mpeg" => "mp3",
        "audio/x-wav" | "audio/wave" => "wav",
        "video/quicktime" => "mov",
        "model/gltf-binary" => "glb",
        "text/plain" => "txt",
        other => other.rsplit(['/', '.']).next().unwrap_or(other),
    }
}
