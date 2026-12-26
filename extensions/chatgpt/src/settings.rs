use axum::{
    Router,
    extract::{Path, Query, RawQuery, State as ExtractState},
    http::HeaderMap,
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use ducktory_extension_sdk::{Failure, HttpResult, base_url, card, owners_only, page};
use maud::html;
use openidconnect::{RedirectUrl, url::Url};
use serde::Deserialize;

use crate::{State, chatgpt, session};

const CONDITIONS: &str = "This sign-in is OpenAI's offer for open-source, locally hosted apps and eligible Plus and Pro accounts. The account is for this installation's one owner and must not be shared with other people.";

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route("/connect", get(connect))
        .route("/callback", get(callback))
        .route("/sign-out/{state}", get(sign_out))
        .route_layer(middleware::from_fn(owners_only))
        .route("/return", get(come_back))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let matara = state.matara()?;
    let account = session::account(&matara).await?;
    let session = session::current(&state, &matara).await?;
    // The link carries a secret, so that no other site can sign the owner out by linking here.
    let sign_out = format!("/sign-out/{}", state.sign_out_state.secret());
    let fragment = html! {
        stack {
            @match (account, session) {
                (Some(account), Some(_)) => {
                    facts {
                        fact label="ChatGPT account" { (account.email.unwrap_or(account.subject)) }
                    }
                    text tone="muted" { (CONDITIONS) }
                    button-link href=(sign_out) { "Sign out" }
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
                        button-link href=(sign_out) { "Sign out" }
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
    let redirect = redirect_address(base_url(&headers)?, state.local_port)?;
    let matara = state.matara()?;
    let host_id = session::host_id(&matara).await?;
    let client_id = session::account(&matara)
        .await?
        .map(|account| account.client_id);
    let (url, attempt) = state.chatgpt.begin(&host_id, client_id, redirect).await?;
    *state.attempt.lock().await = Some(attempt);
    Ok(Redirect::to(url.as_str()))
}

/// OpenAI sends a browser back to `127.0.0.1` only, where the owner is not signed in to Matara.
pub(crate) fn redirect_address(base: &str, local_port: Option<u16>) -> HttpResult<RedirectUrl> {
    let mut address = Url::parse(base)
        .and_then(|base| base.join("return"))
        .map_err(|_| Failure::internal())?;
    address
        .set_host(Some("127.0.0.1"))
        .map_err(|_| Failure::internal())?;
    if local_port.is_some() {
        address
            .set_scheme("http")
            .and_then(|()| address.set_port(local_port))
            .map_err(|()| Failure::internal())?;
    }
    Ok(RedirectUrl::from_url(address))
}

/// Moves the browser on to the address where the owner is signed in.
async fn come_back(headers: HeaderMap, RawQuery(query): RawQuery) -> HttpResult<Redirect> {
    let base = base_url(&headers)?;
    let query = query.unwrap_or_default();
    Ok(Redirect::to(&format!("{base}callback?{query}")))
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    client_id: Option<String>,
}

async fn callback(
    ExtractState(state): ExtractState<State>,
    Query(query): Query<Callback>,
) -> HttpResult<Redirect> {
    let attempt = state
        .attempt
        .lock()
        .await
        .take_if(|attempt| *attempt.state.secret() == query.state)
        .ok_or_else(Failure::forbidden)?;
    let code = query.code.ok_or_else(chatgpt::not_granted)?;
    session::sign_in(&state, &*state.matara()?, attempt, code, query.client_id).await?;
    Ok(Redirect::to("/settings"))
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
        "ChatGPT",
        html! {
            h2 { "Signed out here only" }
            p { "Ducktory forgot the account, but OpenAI did not confirm that the session has ended. Disconnect Ducktory in ChatGPT's settings." }
            p { a href="/settings" { "Back to Settings" } }
        },
    )
    .into_response())
}
