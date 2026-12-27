use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::json;

use super::{Question, Request};
use crate::tests::{KEY, StandIn};

fn yes_or_no() -> Request {
    Request {
        state: "A duck".into(),
        questions: BTreeMap::from([(
            "duck".into(),
            Question::Noul {
                instructions: "Is this a duck?".into(),
            },
        )]),
        images: BTreeMap::new(),
        paths: BTreeMap::from([("asset-1".into(), "duck.png".into())]),
    }
}

#[tokio::test]
async fn a_refusal_gives_typesafes_reason_naming_files_but_never_the_key() {
    let (stand_in, jev) = StandIn::start(StatusCode::OK, json!({})).await;
    let echo = format!("Unknown key {KEY}.");
    for (status, answer, reason) in [
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": "Cannot read asset-1."}),
            "Cannot read duck.png.",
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
