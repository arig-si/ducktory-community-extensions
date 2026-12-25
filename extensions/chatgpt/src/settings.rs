use axum::{
    Router,
    extract::{Query, State as ExtractState},
    http::HeaderMap,
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use ducktory_extension_sdk::{Failure, HttpResult, base_url, card, owners_only, page};
use maud::{Html, html};
use openidconnect::url::Url;
use serde::Deserialize;

use crate::{State, session};

const CONDITIONS: &str = "This sign-in is OpenAI's offer for open-source, locally hosted apps and eligible Plus and Pro accounts. The account is for this installation's one owner and must not be shared with other people.";

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route("/connect", get(connect))
        .route("/sign-out", get(confirm_sign_out))
        .route("/signed-out", get(sign_out))
        .route_layer(middleware::from_fn(owners_only))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let matara = state.matara()?;
    let account = session::account(&matara).await?;
    let session = session::current(&state, &matara).await?;
    let fragment = html! {
        stack {
            @match (account, session) {
                (Some(account), Some(_)) => {
                    facts {
                        fact label="ChatGPT account" { (account.email.unwrap_or(account.subject)) }
                    }
                    text tone="muted" { (CONDITIONS) }
                    button-link href="/sign-out" { "Sign out" }
                }
                (account, _) => {
                    @if account.is_some() {
                        text { "The ChatGPT session has ended. Sign in again." }
                    } @else {
                        text { "Not signed in to ChatGPT." }
                    }
                    text tone="muted" { (CONDITIONS) }
                    button-link href="/connect" { "Sign in with ChatGPT" }
                    @if account.is_some() {
                        button-link href="/sign-out" { "Sign out" }
                    }
                }
            }
        }
    };
    Ok(card(fragment.into_string()))
}

async fn connect(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
) -> HttpResult<Redirect> {
    let settings = Url::parse(base_url(&headers)?)
        .and_then(|base| base.join("/settings"))
        .map_err(|_| Failure::internal())?;
    let matara = state.matara()?;
    let host_id = session::host_id(&matara).await?;
    let client_id = session::account(&matara)
        .await?
        .map(|account| account.client_id);
    let (url, attempt) = state.chatgpt.begin(&host_id, client_id, settings).await?;
    *state.attempt.lock().await = Some(attempt);
    Ok(Redirect::to(url.as_str()))
}

async fn confirm_sign_out(ExtractState(state): ExtractState<State>) -> Html {
    page(
        "ChatGPT",
        html! {
            h2 { "Sign out of ChatGPT" }
            p { "Ducktory ends its session with OpenAI and forgets the account." }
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
        "ChatGPT",
        html! {
            h2 { "Signed out here only" }
            p { "Ducktory forgot the account, but OpenAI did not confirm that the session has ended. Disconnect Ducktory in ChatGPT's settings." }
            p { a href="/settings" { "Back to Settings" } }
        },
    )
    .into_response())
}
