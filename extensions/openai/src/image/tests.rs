use std::{path::Path, process::Stdio};

use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, process::Command};
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::tests::{KEY, Socket, StandIn, connect};

/// The first bytes of a PNG, in base64.
const PNG: &str = "iVBORw0KGgoAAAAN";

/// Answers `storage/get` with a key and `workbench/exec` by running the command in a folder, until the image is answered.
async fn asked_for_an_image(
    status: StatusCode,
    answer: Value,
    options: Value,
    workbench: &Path,
) -> (Value, Option<Value>, usize) {
    let (stand_in, openai) = StandIn::start(status, answer).await;
    let (mut socket, _) = connect(openai).await;
    let mut params = json!({
        "workbenchId": "wb_1", "model": "gpt-image-2.6-flare", "prompt": "A duck",
        "path": "images/a duck",
    });
    params
        .as_object_mut()
        .unwrap()
        .extend(options.as_object().unwrap().clone());
    let request = json!({"jsonrpc": "2.0", "id": 2, "method": "image/generate", "params": params});
    socket
        .send(Message::text(request.to_string()))
        .await
        .unwrap();
    let mut longest = 0;
    loop {
        let text = next(&mut socket).await;
        longest = longest.max(text.len());
        let message: Value = serde_json::from_str(&text).unwrap();
        if message["id"] == 2 && message.get("method").is_none() {
            let sent = stand_in
                .requests
                .lock()
                .unwrap()
                .first()
                .map(|one| one.1.clone());
            return (message, sent, longest);
        }
        let result = if message["method"] == "storage/get" {
            json!({"value": KEY, "secret": true})
        } else {
            assert_eq!(message["method"], "workbench/exec");
            assert_eq!(message["params"]["workbenchId"], "wb_1");
            run(&message["params"], workbench).await
        };
        let reply = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
        socket.send(Message::text(reply.to_string())).await.unwrap();
    }
}

async fn next(socket: &mut Socket) -> String {
    let frame = socket.next().await.unwrap().unwrap();
    frame.into_text().unwrap().to_string()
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
async fn an_image_lands_in_the_workbench() {
    let workbench = TempDir::new().unwrap();
    let answer = json!({"data": [{"b64_json": PNG}], "size": "1280x720"});
    let options = json!({"aspectRatio": "16:9"});
    let (reply, sent, _) =
        asked_for_an_image(StatusCode::OK, answer, options, workbench.path()).await;
    assert_eq!(
        reply["result"],
        json!({"path": "images/a duck.png", "mediaType": "image/png", "warnings": []})
    );
    assert_eq!(
        sent.unwrap(),
        json!({"model": "gpt-image-2.6-flare", "prompt": "A duck", "size": "1280x720", "n": 1})
    );
    let images = workbench.path().join("images");
    let written = std::fs::read(images.join("a duck.png")).unwrap();
    assert_eq!(written, b"\x89PNG\r\n\x1a\n\0\0\0\r");
    assert_eq!(std::fs::read_dir(images).unwrap().count(), 1);
}

#[tokio::test]
async fn an_image_larger_than_a_message_arrives_whole() {
    let workbench = TempDir::new().unwrap();
    let data = format!("{PNG}{}", "AAAA".repeat(2_500_000));
    let answer = json!({"data": [{"b64_json": data}]});
    let (reply, _, longest) =
        asked_for_an_image(StatusCode::OK, answer, json!({}), workbench.path()).await;
    assert_eq!(reply["result"]["path"], "images/a duck.png");
    assert!(longest < 8_000_000);
    let written = std::fs::metadata(workbench.path().join("images/a duck.png")).unwrap();
    assert_eq!(written.len(), 7_500_012);
}

#[tokio::test]
async fn the_agent_reads_why_there_is_no_image() {
    let workbench = TempDir::new().unwrap();
    let refusal = json!({"error": {"code": "moderation_blocked", "message": "Your request was rejected by the safety system."}});
    let status = StatusCode::BAD_REQUEST;
    let (reply, ..) = asked_for_an_image(status, refusal, json!({}), workbench.path()).await;
    assert_eq!(
        reply["error"]["message"],
        "OpenAI generated no image: Your request was rejected by the safety system."
    );

    let options = json!({"aspectRatio": "7:5"});
    let (reply, sent, _) =
        asked_for_an_image(StatusCode::OK, json!({}), options, workbench.path()).await;
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(message.contains("Use one of 1:1, 3:2"), "{message}");
    assert_eq!(sent, None);

    std::fs::write(workbench.path().join("images"), "a file").unwrap();
    let answer = json!({"data": [{"b64_json": PNG}]});
    let (reply, ..) = asked_for_an_image(StatusCode::OK, answer, json!({}), workbench.path()).await;
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Could not write the image into the Workbench: mkdir"),
        "{message}"
    );
}

#[tokio::test]
async fn an_image_of_another_size_warns_about_the_options() {
    let workbench = TempDir::new().unwrap();
    let answer = json!({"data": [{"b64_json": PNG}], "size": "1024x1024"});
    let options = json!({"aspectRatio": "16:9"});
    let (reply, ..) = asked_for_an_image(StatusCode::OK, answer, options, workbench.path()).await;
    assert_eq!(reply["result"]["warnings"], json!(["aspectRatio"]));
}

#[test]
fn every_size_is_one_openai_accepts() {
    for (aspect_ratio, ..) in ASPECT_RATIOS {
        for (resolution, _) in RESOLUTIONS {
            let size = size(Some(aspect_ratio), Some(resolution)).unwrap();
            let (width, height) = size.split_once('x').unwrap();
            let (width, height): (u32, u32) = (width.parse().unwrap(), height.parse().unwrap());
            assert_eq!((width % 16, height % 16), (0, 0), "{size}");
            assert!(width.max(height) <= 3840, "{size}");
            assert!(
                (655_360..=8_294_400).contains(&(width * height)),
                "{aspect_ratio} {resolution}: {size}"
            );
        }
    }
    assert_eq!(size(Some("16:9"), Some("4K")).unwrap(), "3840x2160");
    assert_eq!(size(None, Some("2K")).unwrap(), "2048x2048");
    assert_eq!(size(Some("1:1"), None).unwrap(), "1024x1024");
    assert_eq!(size(None, None).unwrap(), "auto");
}

#[tokio::test]
async fn an_agent_reads_that_openai_is_not_connected() {
    let (_, openai) = StandIn::start(StatusCode::OK, json!({})).await;
    let (mut socket, _) = connect(openai).await;
    let request = json!({"jsonrpc": "2.0", "id": 2, "method": "image/generate", "params": {
        "workbenchId": "wb_1", "model": "gpt-image-2.6-flare", "prompt": "A duck", "path": "duck",
    }});
    let send = Message::text(request.to_string());
    socket.send(send).await.unwrap();
    let asked: Value = serde_json::from_str(&next(&mut socket).await).unwrap();
    assert_eq!(asked["method"], "storage/get");
    let nothing = json!({"jsonrpc": "2.0", "id": asked["id"], "result": null});
    let send = Message::text(nothing.to_string());
    socket.send(send).await.unwrap();
    let reply = next(&mut socket).await;
    assert!(reply.contains("OpenAI is not connected."), "{reply}");
}
