use ducktory_extension_sdk::{RpcError, WebProvider, WebSearchResult, WebSearchResults};
use serde_json::{Value, json};

use crate::openai::OpenAi;

const PROVIDER: &str = "openai";
/// The cheapest of OpenAI's models that has the web search tool.
const MODEL: &str = "gpt-6-luna";

pub(crate) fn providers() -> Vec<WebProvider> {
    vec![WebProvider {
        name: PROVIDER.into(),
        search: true,
        fetch: false,
    }]
}

pub(crate) async fn search(
    openai: &OpenAi,
    key: &str,
    query: &str,
    limit: u32,
) -> Result<WebSearchResults, RpcError> {
    let request = json!({
        "model": MODEL,
        "input": query,
        "reasoning": {"effort": "low"},
        "tools": [{"type": "web_search"}],
        "tool_choice": "required",
        "max_tool_calls": 1,
        "include": ["web_search_call.action.sources"],
        "store": false,
    });
    found(&openai.respond(key, &request).await?, limit)
}

/// What OpenAI wrote, and the pages it cites followed by the others it consulted.
fn found(response: &Value, limit: u32) -> Result<WebSearchResults, RpcError> {
    let mut answer = String::new();
    let mut cited = Vec::new();
    let mut consulted = Vec::new();
    for item in list(&response["output"]) {
        consulted.extend(list(&item["action"]["sources"]));
        for content in list(&item["content"]) {
            answer.push_str(content["text"].as_str().unwrap_or_default());
            cited.extend(
                list(&content["annotations"])
                    .iter()
                    .filter(|annotation| annotation["type"] == "url_citation"),
            );
        }
    }
    if answer.is_empty() {
        return Err(no_answer(response));
    }
    let mut results: Vec<WebSearchResult> = Vec::new();
    for page in cited.into_iter().chain(consulted) {
        // OpenAI's real-time feeds are sources without an address.
        let Some(url) = page["url"].as_str() else {
            continue;
        };
        if results.len() < limit as usize && results.iter().all(|known| known.url != url) {
            results.push(WebSearchResult {
                title: page["title"].as_str().unwrap_or(url).into(),
                url: url.into(),
                snippet: String::new(),
            });
        }
    }
    Ok(WebSearchResults {
        results,
        answer: Some(answer),
    })
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Why OpenAI wrote nothing, in its own words when it gives any.
fn no_answer(response: &Value) -> RpcError {
    let reason = response["error"]["message"]
        .as_str()
        .or(response["incomplete_details"]["reason"].as_str());
    RpcError::internal(match reason {
        Some(reason) => format!("OpenAI did not search: {reason}"),
        None => "OpenAI answered without text.".into(),
    })
}

#[cfg(test)]
mod tests;
