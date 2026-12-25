use serde::{Deserialize, Serialize};

/// A model an Extension offers to agents.
#[derive(Clone, Debug, Serialize)]
pub struct Model {
    pub name: String,
    pub output: Output,
    pub parameters: Parameters,
}

/// What a model makes.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    Image,
}

/// The values a model takes for each option. An empty list: it does not take the option.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Parameters {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aspect_ratio: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resolution: Vec<String>,
}

/// The params of `image/generate`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRequest {
    pub workbench_id: String,
    pub model: String,
    pub prompt: String,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    /// Where the image goes in the Workbench, without a file extension.
    pub path: String,
}

/// The result of `image/generate`, for an image that is in the Workbench.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedImage {
    /// The requested path with the file extension of the image's format.
    pub path: String,
    pub media_type: String,
    /// The options the provider ignored.
    pub warnings: Vec<String>,
}
