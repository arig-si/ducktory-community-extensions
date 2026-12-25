use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use maud::{DOCTYPE, Html, html};

use crate::{Failure, HttpResult};

pub async fn owners_only(request: Request, next: Next) -> Response {
    if request
        .headers()
        .get("matara-user-role")
        .is_none_or(|role| role != "owner")
    {
        return (StatusCode::FORBIDDEN, "Access denied.").into_response();
    }
    next.run(request).await
}

pub fn card(fragment: String) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/vnd.matara.ui+xml")],
        fragment,
    )
}

/// The public address of the Extension's routes, with a trailing slash.
pub fn base_url(headers: &HeaderMap) -> HttpResult<&str> {
    headers
        .get("matara-base-url")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| Failure::bad("Open this page from Ducktory."))
}

pub fn page(extension: &str, content: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (extension) " Extension · Ducktory" }
                style { (Html::from_already_escaped_const(include_str!("page.css"))) }
            }
            body {
                main {
                    header {
                        p.product { "Ducktory Extensions" }
                        h1 { (extension) }
                    }
                    section { (content) }
                }
            }
        }
    }
}
