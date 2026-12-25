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
use serde_json::json;

use crate::{API_KEY, State, scenario::ApiKey};

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route("/connect", get(connect).post(add_key))
        .route("/remove/{secret}", get(remove_key))
        .route_layer(middleware::from_fn(owners_only))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let key = state.matara()?.stored::<ApiKey>(API_KEY).await?;
    let (refused, project) = match &key {
        Some(key) => {
            let (refusal, project) =
                tokio::join!(state.scenario.refusal(key), state.scenario.project(key));
            (matches!(refusal, Ok(Some(_))), project)
        }
        None => (false, None),
    };
    let fragment = html! {
        stack {
            @if refused {
                text { "Scenario no longer accepts the API key." }
            } @else if let Some(project) = project {
                text { "Connected to the project " (project) }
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
        "Scenario",
        html! {
            form method="post" {
                @if let Some(problem) = problem {
                    p role="alert" { (problem) }
                }
                label for="key" { "API key" }
                input #key type="password" name="key" autocomplete="off" required autofocus;
                label for="secret" { "API secret" }
                input #secret type="password" name="secret" autocomplete="off" required;
                button { "Add API key" }
            }
        },
    )
}

async fn add_key(
    ExtractState(state): ExtractState<State>,
    Form(new): Form<ApiKey>,
) -> HttpResult<Response> {
    let key = ApiKey {
        key: new.key.trim().into(),
        secret: new.secret.trim().into(),
    };
    let problem = match state.scenario.refusal(&key).await {
        Ok(None) => {
            state.matara()?.store(API_KEY, json!(key), true).await?;
            return Ok(Redirect::to("/settings").into_response());
        }
        Ok(Some(reason)) => Failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Scenario does not accept this API key: {reason}"),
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
