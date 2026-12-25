use std::{path::Path, process::Stdio};

use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, process::Command};
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::tests::{KEY, StandIn, connect};

/// The first bytes of a PNG, in base64.
const PNG: &str = "iVBORw0KGgoAAAAN";

/// Sends one request as Matara does. Answers `storage/get` with `key` and runs `workbench/exec` in
/// a folder, until the request is answered. Gives the answer and the longest message on the way.
async fn ask(
    openai: OpenAi,
    key: Option<&str>,
    method: &str,
    params: Value,
    workbench: &Path,
) -> (Value, usize) {
    let (mut socket, _) = connect(openai).await;
    let request = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
    socket
        .send(Message::text(request.to_string()))
        .await
        .unwrap();
    let mut longest = 0;
    loop {
        let frame = socket.next().await.unwrap().unwrap();
        let text = frame.into_text().unwrap();
        longest = longest.max(text.len());
        let message: Value = serde_json::from_str(&text).unwrap();
        if message["id"] == 2 && message.get("method").is_none() {
            return (message, longest);
        }
        let result = if message["method"] == "storage/get" {
            json!(key.map(|key| json!({"value": key, "secret": true})))
        } else {
            assert_eq!(message["method"], "workbench/exec");
            assert_eq!(message["params"]["workbenchId"], "wb_1");
            run(&message["params"], workbench).await
        };
        let reply = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
        socket.send(Message::text(reply.to_string())).await.unwrap();
    }
}

async fn generate(openai: OpenAi, input: Value, workbench: &Path) -> (Value, usize) {
    let params = json!({
        "workbenchId": "wb_1", "model": "gpt-image-2.6-flare", "input": input, "folder": "media/a b",
    });
    ask(openai, Some(KEY), "media/generate", params, workbench).await
}

async fn run(params: &Value, folder: &Path) -> Value {
    let command: Vec<String> = serde_json::from_value(params["command"].clone()).unwrap();
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = params["stdin"].as_str().unwrap().to_owned();
    let _ = stdin.write_all(input.as_bytes()).await;
    drop(stdin);
    let output = child.wait_with_output().await.unwrap();
    json!({
        "exitCode": output.status.code(),
        "stdout": "",
        "stderr": String::from_utf8_lossy(&output.stderr),
        "truncated": false,
    })
}

#[tokio::test]
async fn images_land_in_the_workbench() {
    let workbench = TempDir::new().unwrap();
    let answer = json!({
        "created": 1,
        "data": [{"b64_json": PNG}, {"b64_json": PNG}],
        "output_format": "webp",
        "size": "1536x864",
        "safety_identifier": null,
        "usage": {"total_tokens": 7},
    });
    let (stand_in, openai) = StandIn::start(StatusCode::OK, answer).await;
    let input = json!({"prompt": "A duck", "size": "1536x864", "output_format": "webp", "n": 2});
    let (reply, _) = generate(openai, input, workbench.path()).await;

    let mut body = stand_in.requests.lock().unwrap()[0].1.clone();
    assert_eq!(
        body.as_object_mut().unwrap().remove("model").unwrap(),
        "gpt-image-2.6-flare"
    );
    assert_eq!(
        body,
        json!({"prompt": "A duck", "size": "1536x864", "output_format": "webp", "n": 2})
    );

    let result = &reply["result"];
    assert_eq!(
        result["data"],
        json!({"output_format": "webp", "size": "1536x864", "usage": {"total_tokens": 7}})
    );
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    for file in files {
        assert_eq!(file["mediaType"], "image/webp");
        let path = file["path"].as_str().unwrap();
        assert!(path.starts_with("media/a b/image-") && path.ends_with(".webp"));
        let written = std::fs::read(workbench.path().join(path)).unwrap();
        assert_eq!(written, b"\x89PNG\r\n\x1a\n\0\0\0\r");
    }
    let folder = std::fs::read_dir(workbench.path().join("media/a b")).unwrap();
    assert_eq!(folder.count(), 2);
}

#[tokio::test]
async fn an_image_larger_than_a_message_arrives_whole() {
    let workbench = TempDir::new().unwrap();
    let data = format!("{PNG}{}", "AAAA".repeat(2_500_000));
    let answer = json!({"data": [{"b64_json": data}]});
    let (_, openai) = StandIn::start(StatusCode::OK, answer).await;
    let (reply, longest) = generate(openai, json!({"prompt": "A duck"}), workbench.path()).await;
    let file = &reply["result"]["files"][0];
    assert_eq!(file["mediaType"], "image/png");
    assert!(longest < 8_000_000);
    let written = workbench.path().join(file["path"].as_str().unwrap());
    assert_eq!(std::fs::metadata(written).unwrap().len(), 7_500_012);
}

#[tokio::test]
async fn the_agent_reads_why_there_is_no_image() {
    let workbench = TempDir::new().unwrap();
    let refusal = json!({"error": {"code": "moderation_blocked", "message": "Your request was rejected by the safety system."}});
    let not_written = "Could not write the image into the Workbench: mkdir";
    std::fs::write(workbench.path().join("media"), "a file").unwrap();
    for (status, answer, message) in [
        (
            StatusCode::BAD_REQUEST,
            refusal,
            "OpenAI generated no image: Your request was rejected by the safety system.",
        ),
        (
            StatusCode::OK,
            json!({"data": []}),
            "OpenAI answered without image data.",
        ),
        (
            StatusCode::OK,
            json!({"data": [{"b64_json": PNG}]}),
            not_written,
        ),
    ] {
        let (_, openai) = StandIn::start(status, answer).await;
        let (reply, _) = generate(openai, json!({"prompt": "A duck"}), workbench.path()).await;
        let reason = reply["error"]["message"].as_str().unwrap();
        assert!(reason.starts_with(message), "{reason}");
    }
}

async fn look_up(key: Option<&str>, method: &str, params: Value) -> Value {
    let (_, openai) = StandIn::start(StatusCode::OK, json!({})).await;
    ask(openai, key, method, params, Path::new(".")).await.0
}

#[tokio::test]
async fn an_agent_finds_the_models_and_their_input() {
    let list = "mediaModel/list";
    let all = look_up(Some(KEY), list, json!({})).await;
    let models = all["result"]["models"].as_array().unwrap();
    assert_eq!(models.len(), 4);
    assert_eq!(models[0]["name"], "gpt-image-2.6-sunburst");
    assert_eq!(models[0]["kind"], "image");
    let images = look_up(Some(KEY), list, json!({"kind": "image"})).await;
    assert_eq!(images, all);
    let videos = look_up(Some(KEY), list, json!({"kind": "video"})).await;
    assert_eq!(videos["result"]["models"], json!([]));

    let get = "mediaModel/get";
    let details = look_up(Some(KEY), get, json!({"model": "gpt-image-2.5-flare"})).await;
    let schema = &details["result"]["inputSchema"];
    assert_eq!(schema["required"], json!(["prompt"]));
    assert_eq!(schema["additionalProperties"], false);
    let unknown = look_up(Some(KEY), get, json!({"model": "dall-e-3"})).await;
    let reason = &unknown["error"]["message"];
    assert_eq!(*reason, "OpenAI has no image model named dall-e-3.");
}

#[tokio::test]
async fn an_agent_reads_that_openai_is_not_connected() {
    let generate = json!({
        "workbenchId": "wb_1", "model": "gpt-image-2.6-flare", "input": {"prompt": "A duck"}, "folder": "a",
    });
    for (method, params) in [("mediaModel/list", json!({})), ("media/generate", generate)] {
        let reply = look_up(None, method, params).await;
        assert_eq!(
            reply["error"]["message"],
            "OpenAI is not connected. An Owner adds an API key on the Settings page."
        );
    }
}
