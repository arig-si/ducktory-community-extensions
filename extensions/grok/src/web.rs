use std::collections::HashSet;

use ducktory_extension_sdk::{Matara, RpcError};
use serde_json::{Value, json};

use crate::{Service, session};

/// What xAI writes for `query` as `answer`, and up to `limit` of its sources as `results`.
pub(crate) async fn search(
    service: &Service,
    matara: &Matara,
    query: &str,
    limit: usize,
) -> Result<Value, RpcError> {
    let session = session::current(service, matara).await?.ok_or_else(|| {
        RpcError::internal("Not signed in to Grok. An Owner signs in on Matara's Settings page.")
    })?;
    let models = service.grok.chat_models(&session).await?;
    let model = models.first().ok_or_else(|| {
        RpcError::internal("The Grok subscription offers no model to search with.")
    })?;
    let answer = service.grok.web_search(&session, &model.id, query).await?;
    let text = text(&answer);
    let results = sources(&answer, limit);
    if text.is_empty() && results.is_empty() {
        return Err(RpcError::internal(
            "xAI answered without a text or a source.",
        ));
    }
    let mut found = json!({"results": results});
    if !text.is_empty() {
        found["answer"] = json!(text);
    }
    Ok(found)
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
fn sources(answer: &Value, limit: usize) -> Vec<Value> {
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
        .filter(|(url, _)| seen.insert(*url))
        .take(limit)
        .map(|(url, title)| {
            // For a citation in the text, xAI's `title` is only its number.
            let title = title
                .filter(|title| !title.chars().all(|character| character.is_ascii_digit()))
                .unwrap_or(url);
            json!({"title": title, "url": url, "snippet": ""})
        })
        .collect()
}
