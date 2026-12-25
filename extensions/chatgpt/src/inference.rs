use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, State as ExtractState},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use ducktory_extension_sdk::{Failure, HttpResult, INVALID_PARAMS, Matara, Reply, RpcError};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::{Service, State, session};

const NAMESPACE: &str = "ducktory";
const CALLER_AUTHORIZATION: &str = "matara-caller-authorization";

/// OpenAI's standard API prices in USD per million tokens, for requests of up to 272,000 input
/// tokens: input, output, cached input, cache write. The model catalog has none.
const PRICES: [(&str, [f64; 4]); 8] = [
    ("gpt-6.3-astra", [8.0, 40.0, 0.4, 10.0]),
    ("gpt-6.2-astra", [8.0, 40.0, 0.4, 10.0]),
    ("gpt-6-astra", [10.0, 50.0, 1.0, 12.5]),
    ("gpt-6.2-sol", [2.0, 10.0, 0.1, 2.5]),
    ("gpt-6.1-sol", [2.0, 10.0, 0.1, 2.5]),
    ("gpt-6-sol", [2.0, 10.0, 0.2, 2.5]),
    ("gpt-6.1-terra", [1.0, 5.0, 0.05, 1.25]),
    ("gpt-6-luna", [0.1, 0.5, 0.01, 0.125]),
];

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/v1/responses", post(respond))
        .layer(DefaultBodyLimit::disable())
}

/// Answers `inference/open`: where one Work Item's agent finds its model.
pub(crate) async fn open(service: &Service, matara: &Matara, params: Value) -> Reply {
    let work_item = params["workItemId"]
        .as_str()
        .ok_or_else(|| RpcError::invalid_params("workItemId is missing."))?;
    let session = session::current(service, matara)
        .await?
        .ok_or_else(signed_out)?;
    let models = service.chatgpt.models(&session).await?;
    let model = match params["model"].as_str() {
        None => models.first(),
        Some(wanted) => models.iter().find(|id| *id == wanted),
    }
    .ok_or_else(|| RpcError {
        code: INVALID_PARAMS,
        message: format!(
            "The ChatGPT plan does not offer this model. It offers: {}.",
            models.join(", ")
        ),
    })?;
    let mut described = json!({"id": model});
    if let Some((_, [input, output, read, write])) = PRICES.iter().find(|(id, _)| id == model) {
        described["input"] = json!(input);
        described["output"] = json!(output);
        described["cachedRead"] = json!(read);
        described["cachedWrite"] = json!(write);
    }
    Ok(json!({
        "path": "/v1",
        "api": "responses",
        "key": key(&service.inference_secret, work_item),
        "model": described,
    }))
}

/// The Work Item with a signature only this Extension can make, so nothing has to be stored.
fn key(secret: &[u8], work_item: &str) -> String {
    let signature = signer(secret, work_item).finalize().into_bytes();
    format!("{work_item}.{}", hex::encode(signature))
}

fn work_item<'a>(secret: &[u8], key: &'a str) -> Option<&'a str> {
    let (work_item, signature) = key.rsplit_once('.')?;
    let signature = hex::decode(signature).ok()?;
    signer(secret, work_item).verify_slice(&signature).ok()?;
    Some(work_item)
}

fn signer(secret: &[u8], work_item: &str) -> Hmac<Sha256> {
    let mut signer = Hmac::new_from_slice(secret).expect("any length fits");
    signer.update(b"inference:");
    signer.update(work_item.as_bytes());
    signer
}

async fn respond(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Json(request): Json<Value>,
) -> HttpResult<Response> {
    let work_item = headers
        .get(CALLER_AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .and_then(|key| work_item(&state.inference_secret, key))
        .ok_or_else(|| Failure(StatusCode::UNAUTHORIZED, "The key is not valid.".into()))?;
    let matara = state.matara()?;
    let session = session::current(&state, &matara)
        .await?
        .ok_or_else(signed_out)?;
    let answer = state
        .chatgpt
        .respond(&session, &for_the_plan(request))
        .await?;
    tracing::info!(work_item, status = answer.status().as_u16(), "Model call");
    let content_type = answer
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned()
        .unwrap_or_else(|| header::HeaderValue::from_static("text/event-stream"));
    Ok((
        answer.status(),
        [(header::CONTENT_TYPE, content_type)],
        Body::from_stream(answer.bytes_stream()),
    )
        .into_response())
}

/// The plan takes function tools only inside a namespace, and calls in the history must name it.
fn for_the_plan(mut request: Value) -> Value {
    let tools = request["tools"].as_array().cloned().unwrap_or_default();
    if !tools.is_empty() {
        request["tools"] = json!([{
            "type": "namespace",
            "name": NAMESPACE,
            "description": "The tools of this Work Item.",
            "tools": tools,
        }]);
    }
    for item in request["input"].as_array_mut().into_iter().flatten() {
        if item["type"] == "function_call" {
            item["namespace"] = json!(NAMESPACE);
        }
    }
    request
}

fn signed_out() -> Failure {
    Failure(
        StatusCode::UNAUTHORIZED,
        "Nobody is signed in to ChatGPT. An Owner signs in on the Settings page.".into(),
    )
}
