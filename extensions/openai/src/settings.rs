use axum::{
    Router, extract::State as ExtractState, middleware, response::IntoResponse, routing::get,
};
use ducktory_extension_sdk::{HttpResult, card, owners_only};
use maud::html;

use crate::{State, openai::KeyCheck};

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/settings", get(settings))
        .route_layer(middleware::from_fn(owners_only))
}

async fn settings(ExtractState(state): ExtractState<State>) -> HttpResult<impl IntoResponse> {
    let fragment = match &state.openai {
        None => html! {
            stack {
                text { "No OpenAI API key is set." }
                text tone="muted" { "Set OPENAI_API_KEY in the environment of this Extension's service." }
            }
        },
        Some(openai) => match openai.check_key().await? {
            KeyCheck::Accepted => html! {
                stack { text { "The API key is set and OpenAI accepts it." } }
            },
            KeyCheck::Refused(code) => html! {
                stack { text { "The API key is set, but OpenAI refuses it: " (code) } }
            },
        },
    };
    Ok(card(fragment.into_string()))
}
