use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

use crate::RpcError;

#[derive(Clone, Debug)]
pub struct Failure(pub StatusCode, pub String);

pub type HttpResult<T> = Result<T, Failure>;

impl Failure {
    pub fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }

    pub fn forbidden() -> Self {
        Self(StatusCode::FORBIDDEN, "Access denied.".into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, message.into())
    }

    pub fn internal() -> Self {
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The Extension could not complete the request.".into(),
        )
    }

    pub fn upstream(service: &str) -> Self {
        Self(
            StatusCode::BAD_GATEWAY,
            format!("{service} did not complete the request. Try again later."),
        )
    }
}

impl From<Failure> for RpcError {
    fn from(failure: Failure) -> Self {
        Self::internal(failure.1)
    }
}

impl From<RpcError> for Failure {
    fn from(error: RpcError) -> Self {
        Self(StatusCode::BAD_GATEWAY, error.message)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}
