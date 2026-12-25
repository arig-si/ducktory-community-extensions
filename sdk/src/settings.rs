use axum::{
    extract::Request,
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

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
