use axum::{
    Router,
    extract::{Path, State as ExtractState},
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use ducktory_extension_sdk::{Failure, HttpResult, card, owners_only, page};
use maud::html;

use crate::{State, session};

const SECONDS_BETWEEN_LOOKS: &str = "3";

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route("/connect", get(connect))
        .route("/code", get(code))
        .route("/sign-out/{state}", get(sign_out))
        .route_layer(middleware::from_fn(owners_only))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let matara = state.matara()?;
    let session = session::current(&state, &matara).await?;
    let account = session::account(&matara).await?;
    // The link carries a secret, so that no other site can sign the owner out by linking here.
    let sign_out = format!("/sign-out/{}", state.sign_out_state.secret());
    let fragment = html! {
        stack {
            @if session.is_some() {
                facts {
                    fact label="Grok subscription" {
                        (account.map_or("Signed in".into(), |account| {
                            account.email.unwrap_or(account.subject)
                        }))
                    }
                }
                button-link href=(sign_out) { "Sign out" }
            } @else {
                @if account.is_some() {
                    text { "The Grok session has ended. Sign in again." }
                } @else {
                    text { "Not signed in to Grok." }
                }
                button-link href="/connect" { "Sign in with Grok" }
                @if account.is_some() {
                    button-link href=(sign_out) { "Sign out" }
                }
            }
        }
    };
    Ok(card(fragment.into_string()))
}

async fn connect(ExtractState(state): ExtractState<State>) -> HttpResult<Redirect> {
    state.matara()?;
    session::begin(&state).await?;
    Ok(Redirect::to("code"))
}

/// Loads itself again until the owner has answered at xAI.
async fn code(ExtractState(state): ExtractState<State>) -> Response {
    let attempt = state.attempt.lock().await;
    let Some(attempt) = attempt.as_ref() else {
        return Redirect::to("/settings").into_response();
    };
    if let Some(failure) = &attempt.failure {
        return page(
            "Grok",
            html! {
                p { (failure) }
                a.button href="connect" { "Try again" }
            },
        )
        .into_response();
    }
    let page = page(
        "Grok",
        html! {
            p {
                a.button href=(attempt.address) target="_blank" rel="noreferrer" { "Continue at xAI" }
            }
            small { "Code: " (attempt.code) }
        },
    );
    ([("refresh", SECONDS_BETWEEN_LOOKS)], page).into_response()
}

async fn sign_out(
    ExtractState(state): ExtractState<State>,
    Path(secret): Path<String>,
) -> HttpResult<Response> {
    if secret != *state.sign_out_state.secret() {
        return Err(Failure::forbidden());
    }
    if session::sign_out(&state, &*state.matara()?).await? {
        return Ok(Redirect::to("/settings").into_response());
    }
    Ok(page(
        "Grok",
        html! {
            h2 { "Signed out here only" }
            p { "Ducktory forgot the account, but xAI did not confirm that the session has ended. End it in your xAI account." }
            p { a href="/settings" { "Back to Settings" } }
        },
    )
    .into_response())
}
