use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::tests::{KEY, StandIn, connect};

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

fn result(title: &str, url: &str) -> Value {
    json!({"title": title, "url": url, "snippet": ""})
}

/// Sends one request as Matara does, answering `storage/get` with `key`.
async fn ask(openai: OpenAi, key: Option<&str>, method: &str, params: Value) -> Value {
    let (mut socket, _) = connect(openai).await;
    let request = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
    socket
        .send(Message::text(request.to_string()))
        .await
        .unwrap();
    loop {
        let frame = socket.next().await.unwrap().unwrap();
        let message: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
        if message["id"] == 2 && message.get("method").is_none() {
            return message;
        }
        assert_eq!(message["method"], "storage/get");
        let entry = key.map(|key| json!({"value": key, "secret": true}));
        let reply = json!({"jsonrpc": "2.0", "id": message["id"], "result": entry});
        socket.send(Message::text(reply.to_string())).await.unwrap();
    }
}

#[tokio::test]
async fn the_provider_is_listed_only_with_a_key() {
    for (key, providers) in [
        (
            Some(KEY),
            json!([{"name": "openai", "search": true, "fetch": false}]),
        ),
        (None, json!([])),
    ] {
        let (_, openai) = StandIn::start(StatusCode::OK, json!({})).await;
        let answer = ask(openai, key, "webProvider/list", json!({})).await;
        assert_eq!(answer["result"], json!({"providers": providers}));
    }
}

#[tokio::test]
async fn an_agent_searches_the_web_through_matara() {
    let (_, openai) = StandIn::start(StatusCode::OK, response()).await;
    let params = json!({"query": "ducks", "limit": 1, "provider": "openai"});
    let answer = ask(openai, Some(KEY), "web/search", params).await;
    assert_eq!(
        answer["result"],
        json!({
            "results": [result("All about ducks", "https://cited.example")],
            "answer": "Ducks swim.",
        })
    );
}

#[tokio::test]
async fn a_search_is_openais_text_with_the_pages_it_cites_first() {
    let (stand_in, openai) = StandIn::start(StatusCode::OK, response()).await;
    let found = search(&openai, KEY, "ducks", 5).await.unwrap();
    assert_eq!(
        json!(found),
        json!({
            "results": [
                result("All about ducks", "https://cited.example"),
                result("https://consulted.example", "https://consulted.example"),
            ],
            "answer": "Ducks swim.",
        })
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
        json!(found.results),
        json!([result("All about ducks", "https://cited.example")])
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
