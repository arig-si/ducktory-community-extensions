use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::json;

use super::{Answer, Edges, Image, ImageFormat, NoulCriteria, Question, Request};
use crate::tests::{KEY, StandIn};

const IMAGES_HEADER: &str = "typesafe-danger-zone-images";

fn request(question: Question) -> Request {
    Request {
        state: json!("A duck"),
        questions: BTreeMap::from([("question".into(), question)]),
        images: BTreeMap::new(),
    }
}

fn yes_or_no() -> Request {
    request(Question::Noul {
        instructions: Some(json!("Is this a duck?")),
        criteria: None,
    })
}

#[tokio::test]
async fn state_and_questions_go_to_jev_and_typed_answers_come_back() {
    let answer = json!({
        "model": "jev-1.14.0",
        "answers": {
            "duck": {"type": "noul", "noul": 0.9},
            "mood": {"type": "choice", "choice": "calm", "confidence": 0.7, "probabilities": {"calm": 0.8, "angry": 0.2}},
            "size": {"type": "score", "score": 0.2, "confidence": 0.6, "legend": {"0": "Small", "1": "Large"}, "probabilities": {"0": 0.8, "1": 0.2}},
        },
        "usage": {"input_tokens": 120, "output_tokens": 3},
    });
    let (stand_in, jev) = StandIn::start(StatusCode::OK, answer).await;
    let mut request = request(Question::Noul {
        instructions: Some(json!("Is this a duck?")),
        criteria: Some(NoulCriteria {
            yes: Some(json!("A duck")),
            no: None,
        }),
    });
    request.questions = BTreeMap::from([
        ("duck".into(), request.questions.remove("question").unwrap()),
        (
            "mood".into(),
            Question::Choice {
                instructions: None,
                criteria: BTreeMap::from([
                    ("angry".into(), json!(null)),
                    ("calm".into(), json!("At rest")),
                ]),
            },
        ),
        (
            "size".into(),
            Question::Score {
                instructions: None,
                criteria: vec![json!("Small"), json!("Large")],
            },
        ),
    ]);

    let answers = jev.ask(KEY, &request).await.unwrap();

    assert_eq!(answers.model, "jev-1.14.0");
    assert_eq!(answers.usage.input_tokens, 120);
    assert_eq!(answers.usage.output_tokens, 3);
    assert_eq!(answers.answers["duck"], Answer::Noul { noul: 0.9 });
    assert!(matches!(&answers.answers["mood"], Answer::Choice { choice, .. } if choice == "calm"));
    assert!(matches!(&answers.answers["size"], Answer::Score { score, .. } if *score == 0.2));
    let (headers, body) = stand_in.requests.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    assert!(!headers.contains_key(IMAGES_HEADER));
    assert_eq!(
        body,
        json!({
            "model": "jev-latest",
            "state": "A duck",
            "questions": {
                "duck": {"type": "noul", "instructions": "Is this a duck?", "criteria": {"true": "A duck"}},
                "mood": {"type": "choice", "criteria": {"angry": null, "calm": "At rest"}},
                "size": {"type": "score", "criteria": ["Small", "Large"]},
            },
        })
    );
}

#[tokio::test]
async fn images_go_as_base64_assets_and_turn_images_on() {
    let answer = json!({
        "model": "jev-1.14.0",
        "answers": {"where": {"type": "box", "box": {"top": 0.1, "bottom": 0.5, "left": 0.2, "right": 0.6}, "confidence": null}},
        "usage": {"input_tokens": 500, "output_tokens": 0},
    });
    let (stand_in, jev) = StandIn::start(StatusCode::OK, answer).await;
    let mut request = request(Question::Box {
        instructions: Some(json!("The duck in photo-1")),
    });
    request.state = json!({"photo": "photo-1"});
    request.questions = BTreeMap::from([(
        "where".into(),
        request.questions.remove("question").unwrap(),
    )]);
    request.images.insert(
        "photo-1".into(),
        Image {
            format: ImageFormat::Png,
            data: b"image".to_vec(),
        },
    );
    request.images.insert(
        "photo-2".into(),
        Image {
            format: ImageFormat::Jpg,
            data: b"image".to_vec(),
        },
    );

    let answers = jev.ask(KEY, &request).await.unwrap();

    let edges = Edges {
        top: 0.1,
        bottom: 0.5,
        left: 0.2,
        right: 0.6,
    };
    assert_eq!(
        answers.answers["where"],
        Answer::Box {
            r#box: edges,
            confidence: None
        }
    );
    let (headers, body) = stand_in.requests.lock().unwrap()[0].clone();
    assert_eq!(headers[IMAGES_HEADER], "true");
    assert_eq!(
        body["assets"],
        json!({
            "photo-1": {"format": "png", "data_base64": "aW1hZ2U="},
            "photo-2": {"format": "jpg", "data_base64": "aW1hZ2U="},
        })
    );
}

#[tokio::test]
async fn a_box_question_alone_turns_images_on() {
    let (stand_in, jev) = StandIn::start(StatusCode::BAD_REQUEST, json!({})).await;
    let box_question = request(Question::Box { instructions: None });
    jev.ask(KEY, &box_question).await.unwrap_err();
    assert_eq!(
        stand_in.requests.lock().unwrap()[0].0[IMAGES_HEADER],
        "true"
    );
}

#[tokio::test]
async fn a_refusal_gives_typesafes_reason_but_never_the_key() {
    let (stand_in, jev) = StandIn::start(StatusCode::OK, json!({})).await;
    let echo = format!("Unknown key {KEY}.");
    for (status, answer, reason) in [
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": "Too many levels."}),
            "Too many levels.",
        ),
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": {"error_type": "max_tokens_exceeded", "message": "The request is too long."}}),
            "The request is too long.",
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({"detail": [{"loc": ["body", "questions", 0], "msg": "Field required", "type": "missing", "input": KEY}]}),
            "body.questions.0: Field required",
        ),
        (
            StatusCode::UNAUTHORIZED,
            json!({"detail": "Wrong key ts-te..."}),
            "401 Unauthorized",
        ),
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": echo}),
            "400 Bad Request",
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            json!("slow down"),
            "429 Too Many Requests",
        ),
    ] {
        stand_in.answer_with(status, answer);
        let failure = jev.ask(KEY, &yes_or_no()).await.unwrap_err();
        assert_eq!(failure.1, format!("TypeSafe did not answer: {reason}"));
    }
    assert_eq!(stand_in.requests.lock().unwrap().len(), 6);
}
