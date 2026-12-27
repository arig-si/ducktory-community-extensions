use std::collections::BTreeMap;

use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::tests::{KEY, Socket, StandIn, answer, connect};

const IMAGES_HEADER: &str = "typesafe-danger-zone-images";

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    data.extend(width.to_be_bytes());
    data.extend(height.to_be_bytes());
    data.extend(b"\x08\x02\0\0\0\0\0\0\0\0\0\0\0IDAT\0\0\0\0");
    data
}

fn animated_png() -> Vec<u8> {
    let mut data = png(512, 512);
    data.splice(33..33, *b"\0\0\0\0acTL\0\0\0\0");
    data
}

fn jpeg() -> Vec<u8> {
    b"\xff\xd8\xff\xc0\0\x11\x08\x02\0\x02\0\x03\x01\x22\0\x02\x11\x01\x03\x11\x01\xff\xd9".to_vec()
}

struct Matara {
    socket: Socket,
    jev: StandIn,
    storage: BTreeMap<String, Value>,
    files: BTreeMap<String, Vec<u8>>,
    reads: Vec<String>,
}

impl Matara {
    async fn start(status: StatusCode, answers: Value) -> Self {
        let (jev, client) = StandIn::start(status, answers).await;
        let (socket, _) = connect(client).await;
        Self {
            socket,
            jev,
            storage: BTreeMap::from([("api_key".into(), json!({"value": KEY, "secret": true}))]),
            files: BTreeMap::from([
                ("inputs/reference.jpg".into(), jpeg()),
                ("candidates/a.png".into(), png(512, 512)),
            ]),
            reads: Vec::new(),
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        self.socket
            .send(Message::text(request.to_string()))
            .await
            .unwrap();
        loop {
            let message = self.socket.next().await.unwrap().unwrap();
            let message: Value = serde_json::from_str(&message.into_text().unwrap()).unwrap();
            if message["method"].is_null() {
                return message;
            }
            let result = match message["method"].as_str().unwrap() {
                "workbench/exec" => self.exec(&message["params"]["command"]),
                _ => answer(&mut self.storage, &message),
            };
            let reply = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            self.socket
                .send(Message::text(reply.to_string()))
                .await
                .unwrap();
        }
    }

    fn exec(&mut self, command: &Value) -> Value {
        let path = command[4].as_str().unwrap();
        let file = &self.files[path];
        let stdout = match command[5].as_str() {
            None => {
                self.reads.push(path.into());
                file.len().to_string()
            }
            Some(start) => {
                let start = start.parse::<usize>().unwrap() - 1;
                let length: usize = command[6].as_str().unwrap().parse().unwrap();
                STANDARD.encode(&file[start..file.len().min(start + length)])
            }
        };
        json!({"exitCode": 0, "stdout": stdout, "stderr": "", "truncated": false})
    }

    async fn decide(&mut self, files: Value, questions: Value) -> Value {
        let params = json!({
            "workbenchId": "wb_1", "state": "Reference product photo.", "files": files,
            "questions": questions, "provider": "jev",
        });
        self.call("decision/decide", params).await
    }

    fn asked(&self) -> Vec<(axum::http::HeaderMap, Value)> {
        self.jev.requests.lock().unwrap().clone()
    }
}

fn yes_or_no(files: Value) -> Value {
    json!({"same": {"type": "noul", "instructions": "The same product?", "files": files}})
}

#[tokio::test]
async fn jev_is_listed_only_while_the_key_works() {
    let mut matara = Matara::start(StatusCode::OK, json!({})).await;
    let listed = json!({"providers": [{"name": "jev", "images": true, "video": false}]});
    let answer = matara.call("decisionProvider/list", json!({})).await;
    assert_eq!(answer["result"], listed);

    matara
        .jev
        .answer_with(StatusCode::SERVICE_UNAVAILABLE, json!({}));
    let answer = matara.call("decisionProvider/list", json!({})).await;
    assert_eq!(answer["result"], listed);

    matara.jev.answer_with(StatusCode::UNAUTHORIZED, json!({}));
    let answer = matara.call("decisionProvider/list", json!({})).await;
    assert_eq!(answer["result"], json!({"providers": []}));

    matara.storage.clear();
    let answer = matara.call("decisionProvider/list", json!({})).await;
    assert_eq!(answer["result"], json!({"providers": []}));
    let answer = matara.decide(json!([]), yes_or_no(json!([]))).await;
    assert_eq!(
        answer["error"]["message"],
        "TypeSafe AI is not connected. An Owner adds an API key on the Settings page."
    );
}

#[tokio::test]
async fn each_kind_of_question_is_asked_and_answered() {
    let answers = json!({"model": "jev-1.14.0", "answers": {
        "duck": {"type": "noul", "noul": 0.9},
        "mood": {"type": "choice", "choice": "calm", "confidence": 0.7, "probabilities": {"calm": 0.8, "angry": 0.2}},
        "size": {"type": "score", "score": 1.6, "confidence": 0.6, "legend": {}, "probabilities": {"0": 0.1, "1": 0.2, "2": 0.7}},
    }, "usage": {"input_tokens": 9, "output_tokens": 0}});
    let mut matara = Matara::start(StatusCode::OK, answers).await;
    let answer = matara
        .decide(
            json!([]),
            json!({
                "duck": {"type": "noul", "instructions": "A duck?"},
                "mood": {"type": "choice", "instructions": "Mood?", "criteria": {"angry": "Cross", "calm": "At rest"}},
                "size": {"type": "score", "instructions": "Size?", "criteria": ["small", "medium", "large"]},
                "lost": {"type": "noul", "instructions": "Lost?"},
            }),
        )
        .await;

    assert_eq!(
        answer["result"],
        json!({"answers": {
            "duck": {"noul": 0.9},
            "mood": {"choice": "calm", "confidence": 0.7, "probabilities": {"calm": 0.8, "angry": 0.2}},
            "size": {"score": "large", "confidence": 0.6, "probabilities": {"small": 0.1, "medium": 0.2, "large": 0.7}},
            "lost": {"refused": "Jev gave no answer to this question."},
        }})
    );
    let (headers, body) = matara.asked().remove(0);
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    assert!(!headers.contains_key(IMAGES_HEADER));
    assert_eq!(
        body,
        json!({
            "model": "jev-latest",
            "state": "Reference product photo.",
            "questions": {
                "duck": {"type": "noul", "instructions": "A duck?"},
                "lost": {"type": "noul", "instructions": "Lost?"},
                "mood": {"type": "choice", "instructions": "Mood?", "criteria": {"angry": "Cross", "calm": "At rest"}},
                "size": {"type": "score", "instructions": "Size?", "criteria": ["small", "medium", "large"]},
            },
        })
    );
}

#[tokio::test]
async fn files_are_written_where_they_belong_by_their_asset_keys() {
    let mut matara = Matara::start(StatusCode::OK, json!({"answers": {}})).await;
    let questions = json!({
        "a": {"type": "noul", "instructions": "Same?", "files": ["candidates/a.png"]},
        "b": {"type": "noul", "instructions": "Again?", "files": ["candidates/a.png"]},
    });
    matara
        .decide(json!(["inputs/reference.jpg"]), questions)
        .await;

    let (headers, body) = matara.asked().remove(0);
    assert_eq!(headers[IMAGES_HEADER], "true");
    let assets = body["assets"].as_object().unwrap();
    assert_eq!(assets.len(), 2);
    let key = |data: Vec<u8>, format: &str| {
        let asset = json!({"format": format, "data_base64": STANDARD.encode(data)});
        let (key, _) = assets.iter().find(|(_, found)| **found == asset).unwrap();
        key.clone()
    };
    let reference = key(jpeg(), "jpg");
    let candidate = key(png(512, 512), "png");
    assert_eq!(
        body["state"],
        format!("Reference product photo.\ninputs/reference.jpg: {reference}")
    );
    assert_eq!(
        body["questions"]["a"]["instructions"],
        format!("Same?\ncandidates/a.png: {candidate}")
    );
    assert_eq!(
        body["questions"]["b"]["instructions"],
        format!("Again?\ncandidates/a.png: {candidate}")
    );
    assert_eq!(matara.reads, ["inputs/reference.jpg", "candidates/a.png"]);
}

#[tokio::test]
async fn a_file_jev_does_not_take_is_refused_by_name() {
    let mut matara = Matara::start(StatusCode::OK, json!({})).await;
    for (data, problem) in [
        (
            b"\0\0\0\x18ftypmp42".to_vec(),
            "is not a PNG or JPEG picture, which is all Jev takes.",
        ),
        (
            animated_png(),
            "is an animated PNG, which Jev does not take.",
        ),
        (
            png(100, 512),
            "is 100 by 512 pixels, and Jev takes 280 to 1568 a side.",
        ),
    ] {
        matara.files.insert("in/file".into(), data);
        let answer = matara
            .decide(json!([]), yes_or_no(json!(["in/file"])))
            .await;
        assert_eq!(answer["error"]["message"], format!("in/file {problem}"));
    }
    matara
        .files
        .insert("in/file".into(), vec![0; 16 * 1024 * 1024 + 1]);
    let answer = matara
        .decide(json!(["in/file"]), yes_or_no(json!([])))
        .await;
    assert_eq!(
        answer["error"]["message"],
        "in/file is 16777217 bytes, and at most 16777216 can be read."
    );
    assert!(matara.asked().is_empty());
}

#[tokio::test]
async fn a_question_jev_cannot_take_is_refused_without_asking() {
    let mut matara = Matara::start(StatusCode::OK, json!({})).await;
    let levels: Vec<_> = (0..11).map(|level| level.to_string()).collect();
    let answer = matara
        .decide(
            json!([]),
            json!({
                "many": {"type": "score", "instructions": "?", "criteria": levels},
                "none": {"type": "choice", "instructions": "?", "criteria": {}},
                "twice": {"type": "score", "instructions": "?", "criteria": ["low", "low"]},
            }),
        )
        .await;
    assert_eq!(
        answer["result"],
        json!({"answers": {
            "many": {"refused": "Jev takes 1 to 10 levels, not 11."},
            "none": {"refused": "Jev takes 1 to 255 options, not 0."},
            "twice": {"refused": "Two levels are both \"low\"."},
        }})
    );
    assert!(matara.asked().is_empty());
}
