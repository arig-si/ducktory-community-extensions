use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::RpcError;

/// What a media model makes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    #[serde(rename = "3d")]
    ThreeD,
}

/// One entry of the answer to `mediaModel/list`.
#[derive(Clone, Debug, Serialize)]
pub struct MediaModel {
    pub name: String,
    pub kind: MediaKind,
    /// What the model is for.
    pub description: String,
}

/// The params of `mediaModel/list`.
#[derive(Clone, Debug, Deserialize)]
pub struct MediaModelSearch {
    pub kind: Option<MediaKind>,
    /// What the agent is looking for, in its own words.
    pub query: Option<String>,
    /// The `next_cursor` of the page before.
    pub cursor: Option<String>,
}

/// The answer to `mediaModel/list`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaModelPage {
    pub models: Vec<MediaModel>,
    /// Finds the next page. `None` on the last one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// The models that have a word of the query in their name or description, those with the most
/// words first.
pub(crate) fn matching(mut models: Vec<MediaModel>, query: &str) -> Vec<MediaModel> {
    let query = query.to_lowercase();
    let missing = |model: &MediaModel| {
        let text = format!("{} {}", model.name, model.description).to_lowercase();
        query
            .split_whitespace()
            .filter(|word| !text.contains(word))
            .count()
    };
    let words = query.split_whitespace().count();
    models.retain(|model| missing(model) < words);
    models.sort_by_key(missing);
    models
}

/// The answer to `mediaModel/get`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaModelDetails {
    /// JSON Schema of the model's own input, the provider's where it publishes one.
    pub input_schema: Value,
    /// What the model gives back.
    pub returns: String,
}

impl MediaModelDetails {
    pub(crate) fn check(&self, input: &Value) -> Result<(), RpcError> {
        let validator = jsonschema::validator_for(&self.input_schema).map_err(|error| {
            RpcError::internal(format!("The model's input schema is not usable: {error}"))
        })?;
        let errors: Vec<_> = validator
            .iter_errors(input)
            .map(|error| format!("input{}: {}", error.instance_path(), error.masked()))
            .collect();
        if errors.is_empty() {
            return Ok(());
        }
        Err(RpcError::invalid_params(format!(
            "The input does not fit the model. {}",
            errors.join("; ")
        )))
    }
}

/// The params of `media/generate`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRequest {
    pub workbench_id: String,
    pub model: String,
    /// The model's own input as the agent wrote it. It fits the model's `input_schema`.
    pub input: Value,
    /// The folder in the Workbench the files go in.
    pub folder: String,
}

/// The result of `media/generate`, for files that are in the Workbench.
#[derive(Clone, Debug, Serialize)]
pub struct GeneratedMedia {
    pub files: Vec<MediaFile>,
    /// What else the provider said that is worth keeping, such as a seed or an id for a later input.
    pub data: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFile {
    pub path: String,
    pub media_type: String,
}
