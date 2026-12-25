use axum::{
    Form, Router,
    extract::{Path, State as ExtractState},
    http::StatusCode,
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use ducktory_extension_sdk::{Failure, HttpResult, card, owners_only, page};
use maud::{Html, html};
use serde::Deserialize;
use serde_json::json;

use crate::{API_KEY, State};

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route("/connect", get(connect).post(add_key))
        .route("/remove/{secret}", get(remove_key))
        .route_layer(middleware::from_fn(owners_only))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let key = state.matara()?.stored::<String>(API_KEY).await?;
    let refused = match &key {
        Some(key) => matches!(state.elevenlabs.accepts(key).await, Ok(false)),
        None => false,
    };
    let fragment = html! {
        stack {
            @if refused {
                text { "ElevenLabs no longer accepts the API key." }
            } @else if key.is_some() {
                text { "Connected" }
            } @else {
                text { "Not connected" }
            }
            @if key.is_none() || refused {
                button-link href="/connect" { "Add API key" }
            }
            @if key.is_some() {
                // The link carries a secret, so that no other site can remove the key by linking here.
                button-link href=(format!("/remove/{}", state.remove_secret)) { "Remove key" }
            }
        }
    };
    Ok(card(fragment.into_string()))
}

async fn connect() -> Html {
    form(None)
}

fn form(problem: Option<&str>) -> Html {
    page(
        "ElevenLabs",
        html! {
            form method="post" {
                @if let Some(problem) = problem {
                    p role="alert" { (problem) }
                }
                label for="key" { "API key" }
                input #key type="password" name="key" autocomplete="off" required autofocus;
                button { "Add API key" }
            }
        },
    )
}

#[derive(Deserialize)]
struct NewKey {
    key: String,
}

async fn add_key(
    ExtractState(state): ExtractState<State>,
    Form(new): Form<NewKey>,
) -> HttpResult<Response> {
    let key = new.key.trim();
    let problem = match state.elevenlabs.accepts(key).await {
        Ok(true) => {
            state.matara()?.store(API_KEY, json!(key), true).await?;
            return Ok(Redirect::to("/settings").into_response());
        }
        Ok(false) => Failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ElevenLabs does not accept this API key.".into(),
        ),
        Err(failure) => failure,
    };
    Ok((problem.0, form(Some(&problem.1))).into_response())
}

async fn remove_key(
    ExtractState(state): ExtractState<State>,
    Path(secret): Path<String>,
) -> HttpResult<Redirect> {
    if secret != state.remove_secret {
        return Err(Failure::forbidden());
    }
    state.matara()?.forget(API_KEY).await?;
    Ok(Redirect::to("/settings"))
}
