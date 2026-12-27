use std::collections::HashSet;

use ducktory_extension_sdk::{
    Matara, RpcError, WebProvider, WebSearch, WebSearchResult, WebSearchResults,
};
use serde_json::Value;

use crate::{Service, session};

struct Provider {
    name: &'static str,
    tool: &'static str,
    is_result: fn(&str) -> bool,
}

const PROVIDERS: [Provider; 2] = [
    Provider {
        name: "grok",
        tool: "web_search",
        is_result: |_| true,
    },
    // X search also cites the profiles of the users it looked at.
    Provider {
        name: "x",
        tool: "x_search",
        is_result: |url| url.contains("/status/"),
    },
];

/// Offered only while somebody is signed in.
pub(crate) async fn providers(
    service: &Service,
    matara: &Matara,
) -> Result<Vec<WebProvider>, RpcError> {
    let signed_in = session::current(service, matara).await?.is_some();
    Ok(PROVIDERS
        .iter()
        .filter(|_| signed_in)
        .map(|provider| WebProvider {
            name: provider.name.into(),
            search: true,
            fetch: false,
        })
        .collect())
}

/// What xAI writes for the query as `answer`, and its sources as `results`.
pub(crate) async fn search(
    service: &Service,
    matara: &Matara,
    search: WebSearch,
) -> Result<WebSearchResults, RpcError> {
    let provider = PROVIDERS
        .iter()
        .find(|provider| provider.name == search.provider)
        .ok_or_else(|| {
            RpcError::invalid_params(format!("Grok has no web provider {}.", search.provider))
        })?;
    let session = session::current(service, matara).await?.ok_or_else(|| {
        RpcError::internal("Not signed in to Grok. An Owner signs in on Matara's Settings page.")
    })?;
    let models = service.grok.chat_models(&session).await?;
    let model = models.first().ok_or_else(|| {
        RpcError::internal("The Grok subscription offers no model to search with.")
    })?;
    let answer = service
        .grok
        .web_search(&session, &model.id, provider.tool, &search.query)
        .await?;
    let text = text(&answer);
    let results = sources(&answer, provider, search.limit as usize);
    if text.is_empty() && results.is_empty() {
        return Err(RpcError::internal(
            "xAI answered without a text or a source.",
        ));
    }
    Ok(WebSearchResults {
        results,
        answer: (!text.is_empty()).then_some(text),
    })
}

fn contents(answer: &Value) -> impl Iterator<Item = &Value> {
    answer["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "message")
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter(|content| content["type"] == "output_text")
}

fn text(answer: &Value) -> String {
    contents(answer)
        .filter_map(|content| content["text"].as_str())
        .collect()
}

/// The pages the text cites, then the others xAI says it read.
fn sources(answer: &Value, provider: &Provider, limit: usize) -> Vec<WebSearchResult> {
    let cited = contents(answer)
        .flat_map(|content| content["annotations"].as_array().into_iter().flatten())
        .filter(|annotation| annotation["type"] == "url_citation")
        .filter_map(|annotation| Some((annotation["url"].as_str()?, annotation["title"].as_str())));
    let read = answer["citations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|url| Some((url.as_str()?, None)));
    let mut seen = HashSet::new();
    cited
        .chain(read)
        .filter(|(url, _)| (provider.is_result)(url) && seen.insert(*url))
        .take(limit)
        .map(|(url, title)| {
            // For a citation in the text, xAI's `title` is only its number.
            let title = title
                .filter(|title| !title.chars().all(|character| character.is_ascii_digit()))
                .unwrap_or(url);
            WebSearchResult {
                title: title.into(),
                url: url.into(),
                snippet: String::new(),
            }
        })
        .collect()
}
