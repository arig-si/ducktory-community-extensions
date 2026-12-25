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

const FORWARDED_AUTHORIZATION: &str = "matara-forwarded-authorization";

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/v1/responses", post(respond))
        .layer(DefaultBodyLimit::disable())
}

/// Answers `inference/get`: where one Work Item's agent finds its model.
pub(crate) async fn get(service: &Service, matara: &Matara, params: Value) -> Reply {
    let work_item = params["workItemId"]
        .as_str()
        .ok_or_else(|| RpcError::invalid_params("workItemId is missing."))?;
    let session = session::current(service, matara)
        .await?
        .ok_or_else(signed_out)?;
    let models = service.grok.chat_models(&session).await?;
    let model = match params["model"].as_str() {
        None => models.first(),
        Some(wanted) => models.iter().find(|model| model.is(wanted)),
    }
    .ok_or_else(|| RpcError {
        code: INVALID_PARAMS,
        message: format!(
            "The Grok subscription does not offer this model. It offers: {}.",
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    })?;
    Ok(json!({
        "path": "/v1",
        "api": "responses",
        "key": key(&service.inference_secret, work_item),
        "model": {
            "id": model.id,
            "contextWindow": model.context_length,
            "input": usd_per_million(model.prompt_text_token_price),
            "output": usd_per_million(model.completion_text_token_price),
            "cachedRead": usd_per_million(model.cached_prompt_text_token_price),
        },
    }))
}

/// xAI's prices are US cents per 100 million tokens.
fn usd_per_million(price: f64) -> f64 {
    price / 10_000.0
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
        .get(FORWARDED_AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .and_then(|key| work_item(&state.inference_secret, key))
        .ok_or_else(|| unauthorized("The key is not valid."))?;
    let matara = state.matara()?;
    if matara.work_item_ended(work_item).await? {
        return Err(unauthorized("The Work Item has ended."));
    }
    let session = session::current(&state, &matara)
        .await?
        .ok_or_else(signed_out)?;
    let answer = state.grok.respond(&session, &request).await?;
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

fn signed_out() -> Failure {
    unauthorized("Nobody is signed in to Grok. An Owner signs in on the Settings page.")
}

fn unauthorized(message: &str) -> Failure {
    Failure(StatusCode::UNAUTHORIZED, message.into())
}
