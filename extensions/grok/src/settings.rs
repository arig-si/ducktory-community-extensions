use axum::{
    Router,
    extract::{Query, State as ExtractState},
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use ducktory_extension_sdk::{Failure, HttpResult, card, owners_only, page};
use maud::{Html, html};
use serde::Deserialize;

use crate::{State, session};

const SECONDS_BETWEEN_LOOKS: &str = "3";

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route("/connect", get(connect))
        .route("/code", get(code))
        .route("/sign-out", get(confirm_sign_out))
        .route("/signed-out", get(sign_out))
        .route_layer(middleware::from_fn(owners_only))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let matara = state.matara()?;
    let session = session::current(&state, &matara).await?;
    let account = session::account(&matara).await?;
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
                button-link href="/sign-out" { "Sign out" }
            } @else {
                @if account.is_some() {
                    text { "The Grok session has ended. Sign in again." }
                } @else {
                    text { "Not signed in to Grok." }
                }
                button-link href="/connect" { "Sign in with Grok" }
                @if account.is_some() {
                    button-link href="/sign-out" { "Sign out" }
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
                h2 { "Not signed in" }
                p { (failure) }
                p { a href="connect" { "Try again" } }
                p { a href="/settings" { "Back to Settings" } }
            },
        )
        .into_response();
    }
    let page = page(
        "Grok",
        html! {
            h2 { "Approve the sign-in at xAI" }
            p { "Your code is " strong { (attempt.code) } "." }
            p {
                a href=(attempt.address) target="_blank" rel="noreferrer" { "Open xAI" }
                " and check that it shows the same code. Then come back: this page goes to Settings when you are signed in."
            }
        },
    );
    ([("refresh", SECONDS_BETWEEN_LOOKS)], page).into_response()
}

async fn confirm_sign_out(ExtractState(state): ExtractState<State>) -> Html {
    page(
        "Grok",
        html! {
            h2 { "Sign out of Grok" }
            p { "Ducktory ends its session with xAI and forgets the account." }
            form action="signed-out" {
                input type="hidden" name="state" value=(state.sign_out_state.secret());
                button { "Sign out" }
            }
        },
    )
}

#[derive(Deserialize)]
struct SignOut {
    state: String,
}

async fn sign_out(
    ExtractState(state): ExtractState<State>,
    Query(query): Query<SignOut>,
) -> HttpResult<Response> {
    if query.state != *state.sign_out_state.secret() {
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
