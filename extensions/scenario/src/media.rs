use ducktory_extension_sdk::{
    GeneratedMedia, Matara, MediaFile, MediaKind, MediaModel, MediaModelDetails, MediaRequest,
    RpcError,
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
    ("elevenlabs-voice", "model_elevenlabs-tts-v4"),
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

/// The account's own models and workflows, then the public models Scenario features.
pub(crate) async fn list(
    scenario: &Scenario,
    key: &ApiKey,
    kind: Option<MediaKind>,
) -> Result<Vec<MediaModel>, RpcError> {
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
    let featured = [("privacy", "public"), ("tags", "sc:featured")];
    let (trained, workflows, featured) = tokio::join!(
        scenario.all(key, "models", &trained),
        scenario.all(key, "workflows", &ready),
        scenario.all(key, "models", &featured),
    );
    let trained = trained?;
    // A key can be one that may not read workflows.
    let workflows = workflows.unwrap_or_default();
    let featured = featured?;
    Ok(trained
        .iter()
        .filter_map(|model| entry(model, model_kind(model)?, "The account's own model."))
        .chain(workflows.iter().filter_map(|workflow| {
            entry(
                workflow,
                workflow_kind(workflow)?,
                "The account's own workflow.",
            )
        }))
        .chain(
            featured
                .iter()
                .filter_map(|model| entry(model, model_kind(model)?, "")),
        )
        .filter(|model| kind.is_none_or(|kind| kind == model.kind))
        .collect())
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

/// What the model makes, from capabilities such as `txt2img` and `inpaint`. `None` for what Matara
/// has no kind for, such as 3D.
fn model_kind(model: &Value) -> Option<MediaKind> {
    if model["type"] == "elevenlabs-voice" {
        return Some(MediaKind::Audio);
    }
    let capabilities = model["capabilities"].as_array()?.iter();
    capabilities
        .filter_map(Value::as_str)
        .find_map(|capability| {
            let makes = capability.split_once('2').map_or("img", |(_, makes)| makes);
            match makes.split('_').next()? {
                "img" => Some(MediaKind::Image),
                "video" => Some(MediaKind::Video),
                "audio" => Some(MediaKind::Audio),
                _ => None,
            }
        })
}

fn workflow_kind(workflow: &Value) -> Option<MediaKind> {
    let kinds = workflow["outputAssetKinds"].as_array()?.iter();
    kinds.filter_map(Value::as_str).find_map(|kind| match kind {
        "image" => Some(MediaKind::Image),
        "video" => Some(MediaKind::Video),
        "audio" => Some(MediaKind::Audio),
        _ => None,
    })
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
