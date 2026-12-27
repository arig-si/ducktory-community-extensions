use ducktory_extension_sdk::{
    Matara, RpcError, WebProvider, WebSearch, WebSearchResult, WebSearchResults,
};
use serde_json::{Value, json};

use crate::{Service, inference, session};

const NAME: &str = "chatgpt";

pub(crate) async fn providers(
    service: &Service,
    matara: &Matara,
) -> Result<Vec<WebProvider>, RpcError> {
    let signed_in = session::current(service, matara).await?.is_some();
    Ok(signed_in
        .then(|| WebProvider {
            name: NAME.into(),
            search: true,
            fetch: false,
        })
        .into_iter()
        .collect())
}

pub(crate) async fn search(
    service: &Service,
    matara: &Matara,
    search: WebSearch,
) -> Result<WebSearchResults, RpcError> {
    let session = session::current(service, matara)
        .await?
        .ok_or_else(inference::signed_out)?;
    let models = service.chatgpt.models(&session).await?;
    let model = models
        .first()
        .ok_or_else(|| RpcError::internal("The ChatGPT plan offers no model."))?;
    let mut found = service
        .chatgpt
        .search(&session, &model.slug, &search.query)
        .await?;
    found.results.truncate(search.limit as usize);
    tracing::info!(results = found.results.len(), "Web search");
    Ok(found)
}

pub(crate) fn request(model: &str, query: &str) -> Value {
    json!({
        "model": model,
        "input": [{"role": "user", "content": query}],
        "tools": [{"type": "web_search"}],
        "tool_choice": "required",
        "include": ["web_search_call.action.sources"],
        "store": false,
        "stream": true,
    })
}

pub(crate) fn found(events: &str) -> Result<WebSearchResults, String> {
    let mut answer = String::new();
    let mut cited = Vec::new();
    let mut consulted = Vec::new();
    let events = events
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok());
    for event in events {
        match event["type"].as_str() {
            Some("response.output_item.done") => {
                let item = &event["item"];
                for source in each(&item["action"]["sources"]) {
                    consulted.extend(result_of(source));
                }
                for part in each(&item["content"]) {
                    answer.push_str(part["text"].as_str().unwrap_or_default());
                    for annotation in each(&part["annotations"]) {
                        if annotation["type"] == "url_citation" {
                            cited.extend(result_of(annotation));
                        }
                    }
                }
            }
            Some("response.completed") => {
                let mut results: Vec<WebSearchResult> = Vec::new();
                for result in cited.into_iter().chain(consulted) {
                    if !results.iter().any(|kept| kept.url == result.url) {
                        results.push(result);
                    }
                }
                return Ok(WebSearchResults {
                    results,
                    answer: Some(answer).filter(|answer| !answer.is_empty()),
                });
            }
            Some("response.failed") => return Err(message(&event["response"]["error"])),
            Some("response.incomplete") => {
                return Err(message(&event["response"]["incomplete_details"]));
            }
            Some("error") => return Err(message(&event)),
            _ => {}
        }
    }
    Err("OpenAI ended the answer before it was complete.".into())
}

fn each(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn result_of(value: &Value) -> Option<WebSearchResult> {
    let url = value["url"].as_str()?;
    Some(WebSearchResult {
        title: value["title"].as_str().unwrap_or(url).into(),
        url: url.into(),
        snippet: String::new(),
    })
}

fn message(error: &Value) -> String {
    error["message"]
        .as_str()
        .or_else(|| error["error"]["message"].as_str())
        .or_else(|| error["reason"].as_str())
        .or_else(|| error["code"].as_str())
        .map(String::from)
        .unwrap_or_else(|| error.to_string())
}
