use serde::{Deserialize, Serialize};

/// One entry of the answer to `webProvider/list`.
#[derive(Clone, Debug, Serialize)]
pub struct WebProvider {
    /// A plain name, such as `grok`. Agents choose a provider by it.
    pub name: String,
    /// Whether it answers `web/search`.
    pub search: bool,
    /// Whether it answers `web/fetch`.
    pub fetch: bool,
}

/// The answer to `webProvider/list`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct WebProviders {
    pub providers: Vec<WebProvider>,
}

/// The params of `web/search`.
#[derive(Clone, Debug, Deserialize)]
pub struct WebSearch {
    pub query: String,
    /// How many results the agent wants.
    pub limit: u32,
    /// The name of one of the Extension's own providers.
    pub provider: String,
}

/// The answer to `web/search`.
#[derive(Clone, Debug, Serialize)]
pub struct WebSearchResults {
    pub results: Vec<WebSearchResult>,
    /// What the provider wrote from the results, when it writes an answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct WebSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// The params of `web/fetch`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebFetch {
    pub workbench_id: String,
    pub url: String,
    /// The name of one of the Extension's own providers.
    pub provider: String,
}

/// The answer to `web/fetch`.
#[derive(Clone, Debug, Serialize)]
pub struct WebPage {
    pub title: String,
    #[serde(flatten)]
    pub content: WebPageContent,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WebPageContent {
    Text(String),
    /// The file in the Workbench that the Extension wrote the text into.
    Path(String),
}
