use serde_json::{Value, json};

/// What one web search gave.
pub(crate) struct Found {
    pub answer: String,
    pub sources: Vec<Source>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Source {
    pub title: String,
    pub url: String,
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

/// Reads the whole event stream. The cited sources come first, with their titles, then the other
/// pages the search consulted, which have none. An error is OpenAI's message.
pub(crate) fn found(events: &str) -> Result<Found, String> {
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
                    consulted.extend(source_of(source));
                }
                for part in each(&item["content"]) {
                    answer.push_str(part["text"].as_str().unwrap_or_default());
                    for annotation in each(&part["annotations"]) {
                        if annotation["type"] == "url_citation" {
                            cited.extend(source_of(annotation));
                        }
                    }
                }
            }
            Some("response.completed") => {
                let mut sources: Vec<Source> = Vec::new();
                for source in cited.into_iter().chain(consulted) {
                    if !sources.iter().any(|kept| kept.url == source.url) {
                        sources.push(source);
                    }
                }
                return Ok(Found { answer, sources });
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

fn source_of(value: &Value) -> Option<Source> {
    Some(Source {
        title: value["title"].as_str().unwrap_or_default().into(),
        url: value["url"].as_str()?.into(),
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
