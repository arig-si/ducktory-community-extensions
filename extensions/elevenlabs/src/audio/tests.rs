use std::{path::Path, process::Stdio};

use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, process::Command};
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::tests::{KEY, StandIn, connect, may_not};

/// Not text, as audio is not.
const AUDIO: &[u8] = b"ID3\x04\0\xff\xfb";

/// Sends one request as Matara does. Answers `storage/get` with `key` and runs `workbench/exec` in
/// a folder, until the request is answered. Gives the answer and the longest message on the way.
async fn ask(
    elevenlabs: ElevenLabs,
    key: Option<&str>,
    method: &str,
    params: Value,
    workbench: &Path,
) -> (Value, usize) {
    let (mut socket, _) = connect(elevenlabs).await;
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

async fn generate(
    elevenlabs: ElevenLabs,
    model: &str,
    input: Value,
    workbench: &Path,
) -> (Value, usize) {
    let params = json!({
        "workbenchId": "wb_1", "model": model, "input": input, "folder": "media/a b",
    });
    ask(elevenlabs, Some(KEY), "media/generate", params, workbench).await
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

async fn look_up(elevenlabs: ElevenLabs, method: &str, params: Value) -> Value {
    ask(elevenlabs, Some(KEY), method, params, Path::new("."))
        .await
        .0
}

#[tokio::test]
async fn speech_lands_in_the_workbench() {
    let workbench = TempDir::new().unwrap();
    let (stand_in, elevenlabs) = StandIn::start().await;
    stand_in.answer_audio(
        "/v1/text-to-speech/voice%2F1",
        &[("request-id", "req_1"), ("character-cost", "6")],
        AUDIO,
    );
    let input = json!({
        "voice_id": "voice/1", "text": "Quack.", "voice_settings": {"speed": 1.1},
        "output_format": "opus_48000_32", "enable_logging": false,
    });
    let (reply, _) = generate(elevenlabs, "eleven_v4", input, workbench.path()).await;

    let sent = stand_in.requests.lock().unwrap().last().unwrap().clone();
    assert_eq!(sent.method, Method::POST);
    assert_eq!(
        sent.uri,
        "/v1/text-to-speech/voice%2F1?output_format=opus_48000_32&enable_logging=false"
    );
    assert_eq!(sent.headers["xi-api-key"], KEY);
    let body: Value = serde_json::from_slice(&sent.body).unwrap();
    assert_eq!(
        body,
        json!({"model_id": "eleven_v4", "text": "Quack.", "voice_settings": {"speed": 1.1}})
    );

    let result = &reply["result"];
    assert_eq!(
        result["data"],
        json!({"request_id": "req_1", "character_cost": "6"})
    );
    let file = &result["files"][0];
    assert_eq!(file["mediaType"], "audio/ogg");
    let path = file["path"].as_str().unwrap();
    assert!(path.starts_with("media/a b/speech-") && path.ends_with(".opus"));
    assert_eq!(std::fs::read(workbench.path().join(path)).unwrap(), AUDIO);
}

#[tokio::test]
async fn each_kind_of_audio_has_its_endpoint() {
    let workbench = TempDir::new().unwrap();
    let line = json!({"voice_id": "v1", "text": "Quack."});
    let chunk = json!({"text": "[Intro]", "duration_ms": 3000, "positive_styles": ["duck pop"]});
    let plan = json!({"composition_plan": {"chunks": [chunk]}});
    for (model, id, endpoint, input, name) in [
        (
            "eleven_v3/text-to-dialogue",
            "eleven_v3",
            "/v1/text-to-dialogue",
            json!({"inputs": [line]}),
            "dialogue",
        ),
        (
            "eleven_text_to_sound_v3",
            "eleven_text_to_sound_v3",
            "/v1/sound-generation",
            json!({"text": "A splash"}),
            "sound",
        ),
        ("music_v2_5", "music_v2_5", "/v1/music", plan, "music"),
    ] {
        let (stand_in, elevenlabs) = StandIn::start().await;
        stand_in.answer_audio(endpoint, &[("song-id", "song_1")], AUDIO);
        let (reply, _) = generate(elevenlabs, model, input.clone(), workbench.path()).await;
        let sent = stand_in.requests.lock().unwrap().last().unwrap().clone();
        assert_eq!(sent.uri, endpoint);
        let mut body = input;
        body["model_id"] = json!(id);
        assert_eq!(serde_json::from_slice::<Value>(&sent.body).unwrap(), body);
        let file = &reply["result"]["files"][0];
        assert_eq!(file["mediaType"], "audio/mpeg");
        let path = file["path"].as_str().unwrap();
        assert!(path.starts_with(&format!("media/a b/{name}-")), "{path}");
        assert!(path.ends_with(".mp3"), "{path}");
        assert_eq!(reply["result"]["data"], json!({"song_id": "song_1"}));
    }
}

#[tokio::test]
async fn audio_larger_than_a_message_arrives_whole() {
    let workbench = TempDir::new().unwrap();
    let (stand_in, elevenlabs) = StandIn::start().await;
    let audio: Vec<u8> = (0..7_500_001_u32).map(|n| (n % 251) as u8).collect();
    stand_in.answer_audio("/v1/music", &[], &audio);
    let input = json!({"prompt": "A duck song"});
    let (reply, longest) = generate(elevenlabs, "music_v2", input, workbench.path()).await;
    assert!(longest < 8_000_000);
    let path = reply["result"]["files"][0]["path"].as_str().unwrap();
    assert!(std::fs::read(workbench.path().join(path)).unwrap() == audio);
}

#[tokio::test]
async fn the_agent_reads_why_there_is_no_audio() {
    let workbench = TempDir::new().unwrap();
    let sound = "/v1/sound-generation";
    let refusal = json!({"detail": {
        "type": "payment_required", "code": "quota_exceeded",
        "message": "This request exceeds your quota.", "request_id": "r",
    }});
    let invalid = json!({"detail": [
        {"type": "greater_than_equal", "loc": ["body", "duration_seconds"], "msg": "Input should be greater than or equal to 0.5", "input": 0},
    ]});
    for (status, answer, message) in [
        (
            StatusCode::PAYMENT_REQUIRED,
            refusal,
            "ElevenLabs generated no audio: This request exceeds your quota.",
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            invalid,
            "ElevenLabs generated no audio: body.duration_seconds: Input should be greater than or equal to 0.5",
        ),
        (
            StatusCode::BAD_GATEWAY,
            json!("no detail"),
            "ElevenLabs generated no audio: 502 Bad Gateway",
        ),
    ] {
        let (stand_in, elevenlabs) = StandIn::start().await;
        stand_in.answer(sound, status, answer);
        let input = json!({"text": "A splash"});
        let model = "eleven_text_to_sound_v3";
        let (reply, _) = generate(elevenlabs, model, input, workbench.path()).await;
        assert_eq!(reply["error"]["message"], message);
        assert_eq!(stand_in.requests.lock().unwrap().len(), 1);
    }

    let (stand_in, elevenlabs) = StandIn::start().await;
    stand_in.answer_audio(sound, &[], &[]);
    let input = json!({"text": "A splash"});
    let model = "eleven_text_to_sound_v3";
    let (reply, _) = generate(elevenlabs, model, input, workbench.path()).await;
    let reason = &reply["error"]["message"];
    assert_eq!(*reason, "ElevenLabs answered without audio.");
}

#[tokio::test]
async fn an_agent_finds_the_models() {
    let list = "mediaModel/list";
    let (_, elevenlabs) = StandIn::start().await;
    let audio = look_up(elevenlabs, list, json!({"kind": "audio"})).await;
    let models = audio["result"]["models"].as_array().unwrap();
    assert_eq!(models.len(), 10);
    assert_eq!(models[0]["name"], "eleven_v4");
    assert!(models.iter().all(|model| model["kind"] == "audio"));
    let (_, elevenlabs) = StandIn::start().await;
    let images = look_up(elevenlabs, list, json!({"kind": "image"})).await;
    assert_eq!(images["result"]["models"], json!([]));
    let (_, elevenlabs) = StandIn::start().await;
    let unknown = look_up(elevenlabs, "mediaModel/get", json!({"model": "music_v1"})).await;
    assert_eq!(
        unknown["error"]["message"],
        "ElevenLabs has no media model music_v1."
    );
}

fn voice(id: &str, name: &str, category: &str, labels: Value) -> Value {
    json!({"voice_id": id, "name": name, "category": category, "labels": labels, "samples": null})
}

#[tokio::test]
async fn an_agent_reads_the_voices_and_effects_of_the_account() {
    let labels = json!({"accent": "american", "gender": "male"});
    for (model, field) in [
        ("eleven_v4", "/properties/voice_id"),
        (
            "eleven_v4/text-to-dialogue",
            "/properties/inputs/items/properties/voice_id",
        ),
    ] {
        let (stand_in, elevenlabs) = StandIn::start().await;
        let first = json!({
            "voices": [voice("v1", "Roger", "premade", labels.clone())],
            "has_more": true, "next_page_token": "next", "total_count": 2,
        });
        let second = json!({
            "voices": [voice("v2", "Neer", "cloned", json!({}))],
            "has_more": false, "next_page_token": null, "total_count": 2,
        });
        let pages = "/v2/voices?page_size=100";
        stand_in.answer(pages, StatusCode::OK, first);
        let next = format!("{pages}&next_page_token=next");
        stand_in.answer(&next, StatusCode::OK, second);
        let catalog = json!({
            "filter_presets": [{"filter_preset_id": "phone", "name": "Phone", "description": "A phone line."}],
            "environments": [{"environment_id": "hall", "name": "Hall", "description": null}],
            "background_noises": [],
        });
        stand_in.answer("/v1/audio-effects/catalog", StatusCode::OK, catalog);

        let answer = look_up(elevenlabs, "mediaModel/get", json!({"model": model})).await;
        let schema = &answer["result"]["inputSchema"];
        let description = |field: &str| {
            let description = &schema.pointer(field).unwrap()["description"];
            description.as_str().unwrap().to_owned()
        };
        let voices = description(field);
        assert!(
            voices.ends_with(
                "The account's voices:\n- v2: Neer (cloned)\n- v1: Roger (premade, american, male)"
            ),
            "{voices}"
        );
        let effects = "/properties/audio_effects/properties";
        let filters = description(&format!("{effects}/filter_preset_id"));
        assert!(filters.ends_with("The ids:\n- phone: A phone line."));
        let rooms = description(&format!("{effects}/environment_id"));
        assert!(rooms.ends_with("The ids:\n- hall: Hall"));
    }
}

#[tokio::test]
async fn a_key_that_may_not_list_voices_still_makes_speech() {
    let workbench = TempDir::new().unwrap();
    let (stand_in, elevenlabs) = StandIn::start().await;
    let refusal = may_not("voices_read");
    stand_in.answer("/v2/voices", StatusCode::UNAUTHORIZED, refusal);
    let answer = look_up(elevenlabs, "mediaModel/get", json!({"model": "eleven_v3"})).await;
    let voice = &answer["result"]["inputSchema"]["properties"]["voice_id"]["description"];
    let voice = voice.as_str().unwrap();
    assert!(
        voice.contains("missing the permission voices_read"),
        "{voice}"
    );

    let (stand_in, elevenlabs) = StandIn::start().await;
    stand_in.answer_audio("/v1/text-to-speech/v1", &[], AUDIO);
    let input = json!({"voice_id": "v1", "text": "Quack."});
    let (reply, _) = generate(elevenlabs, "eleven_v3", input, workbench.path()).await;
    assert_eq!(reply["result"]["files"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_agent_reads_that_elevenlabs_is_not_connected() {
    let input = json!({"text": "A splash"});
    let model = "eleven_text_to_sound_v3";
    let request = json!({"workbenchId": "wb_1", "model": model, "input": input, "folder": "a"});
    for (method, params) in [
        ("mediaModel/list", json!({})),
        ("mediaModel/get", json!({"model": model})),
        ("media/generate", request),
    ] {
        let (_, elevenlabs) = StandIn::start().await;
        let (reply, _) = ask(elevenlabs, None, method, params, Path::new(".")).await;
        assert_eq!(
            reply["error"]["message"],
            "ElevenLabs is not connected. An Owner adds an API key on the Settings page."
        );
    }
}
