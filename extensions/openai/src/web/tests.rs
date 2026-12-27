use axum::http::StatusCode;

use super::*;
use crate::tests::{KEY, StandIn};

fn response() -> Value {
    json!({
        "status": "completed",
        "output": [
            {"type": "reasoning", "summary": []},
            {"type": "web_search_call", "status": "completed", "action": {
                "type": "search",
                "query": "ducks",
                "sources": [
                    {"type": "url", "url": "https://consulted.example"},
                    {"type": "url", "url": "https://cited.example"},
                    {"type": "api", "name": "oai-weather"},
                ],
            }},
            {"type": "message", "role": "assistant", "content": [{
                "type": "output_text",
                "text": "Ducks swim.",
                "annotations": [
                    {"type": "url_citation", "start_index": 0, "end_index": 5, "title": "All about ducks", "url": "https://cited.example"},
                    {"type": "url_citation", "start_index": 6, "end_index": 10, "title": "All about ducks", "url": "https://cited.example"},
                ],
            }]},
        ],
    })
}

fn source(title: &str, url: &str) -> Source {
    Source {
        title: title.into(),
        url: url.into(),
    }
}

#[tokio::test]
async fn a_search_is_openais_text_with_the_pages_it_cites_first() {
    let (stand_in, openai) = StandIn::start(StatusCode::OK, response()).await;
    let found = search(&openai, KEY, "ducks", 5).await.unwrap();
    assert_eq!(
        found,
        Found {
            results: vec![
                source("All about ducks", "https://cited.example"),
                source("https://consulted.example", "https://consulted.example"),
            ],
            answer: Some("Ducks swim.".into()),
        }
    );
    let (headers, body) = stand_in.requests.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    assert_eq!(
        body,
        json!({
            "model": "gpt-6-luna",
            "input": "ducks",
            "reasoning": {"effort": "low"},
            "tools": [{"type": "web_search"}],
            "tool_choice": "required",
            "max_tool_calls": 1,
            "include": ["web_search_call.action.sources"],
            "store": false,
        })
    );
}

#[tokio::test]
async fn a_search_gives_no_more_results_than_asked_for() {
    let (_, openai) = StandIn::start(StatusCode::OK, response()).await;
    let found = search(&openai, KEY, "ducks", 1).await.unwrap();
    assert_eq!(
        found.results,
        [source("All about ducks", "https://cited.example")]
    );
}

#[tokio::test]
async fn a_refused_search_gives_openais_words_but_never_the_key() {
    let words = "You exceeded your current quota.";
    let reason = json!({"error": {"code": "insufficient_quota", "message": words}});
    let (stand_in, openai) = StandIn::start(StatusCode::TOO_MANY_REQUESTS, reason).await;
    let error = search(&openai, KEY, "ducks", 5).await.unwrap_err();
    assert_eq!(error.message, format!("OpenAI did not search: {words}"));
    assert_eq!(stand_in.requests.lock().unwrap().len(), 1);

    let wrong_key = json!({"error": {"code": "invalid_api_key", "message": format!("Incorrect API key provided: {KEY}.")}});
    stand_in.answer_with(StatusCode::UNAUTHORIZED, wrong_key);
    let error = search(&openai, KEY, "ducks", 5).await.unwrap_err();
    assert_eq!(error.message, "OpenAI did not search: invalid_api_key");
}

#[tokio::test]
async fn an_answer_without_text_is_an_error_with_openais_reason() {
    let failed =
        json!({"status": "failed", "error": {"message": "The server had an error."}, "output": []});
    let (stand_in, openai) = StandIn::start(StatusCode::OK, failed).await;
    let error = search(&openai, KEY, "ducks", 5).await.unwrap_err();
    assert_eq!(
        error.message,
        "OpenAI did not search: The server had an error."
    );

    stand_in.answer_with(StatusCode::OK, json!({"status": "completed", "output": []}));
    let error = search(&openai, KEY, "ducks", 5).await.unwrap_err();
    assert_eq!(error.message, "OpenAI answered without text.");
}
