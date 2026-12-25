use axum::{
    Router,
    extract::{Query, State as ExtractState},
    response::Redirect,
    routing::get,
};
use ducktory_extension_sdk::{Failure, HttpResult};
use serde::Deserialize;

use crate::{State, chatgpt, session};

/// Where OpenAI sends the owner's browser back, on `127.0.0.1` and without the Extension's key.
pub(crate) fn router(state: State) -> Router {
    Router::new()
        .route("/callback", get(callback))
        .with_state(state)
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
    let settings = attempt.settings.to_string();
    session::sign_in(&state, &*state.matara()?, attempt, code, query.client_id).await?;
    Ok(Redirect::to(&settings))
}
