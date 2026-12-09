use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Erro do host, compartilhado entre as traits de integração e as rotas HTTP.
#[derive(Clone, Debug, thiserror::Error)]
pub enum HostError {
    #[error("sessão não encontrada: {0}")]
    NotFound(String),
    #[error("requisição inválida: {0}")]
    Invalid(String),
    #[error("credencial ausente ou inválida")]
    Unauthorized,
    #[error("acesso negado: {0}")]
    Forbidden(String),
    #[error("conflito: {0}")]
    Conflict(String),
    #[error("indisponível: {0}")]
    Unavailable(String),
    #[error("payload muito grande: {0}")]
    PayloadTooLarge(String),
    #[error("muitas requisições: {0}")]
    TooManyRequests(String),
    #[error("falha interna: {0}")]
    Internal(String),
}

impl From<std::io::Error> for HostError {
    fn from(error: std::io::Error) -> Self {
        HostError::Internal(error.to_string())
    }
}

/// Erro serializável devolvido pelas rotas HTTP.
#[derive(Clone, Debug)]
pub struct ApiError(pub HostError);

impl From<HostError> for ApiError {
    fn from(error: HostError) -> Self {
        ApiError(error)
    }
}

impl ApiError {
    fn status(&self) -> StatusCode {
        match self.0 {
            HostError::NotFound(_) => StatusCode::NOT_FOUND,
            HostError::Invalid(_) => StatusCode::BAD_REQUEST,
            HostError::Unauthorized => StatusCode::UNAUTHORIZED,
            HostError::Forbidden(_) => StatusCode::FORBIDDEN,
            HostError::Conflict(_) => StatusCode::CONFLICT,
            HostError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            HostError::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            HostError::TooManyRequests(_) => StatusCode::TOO_MANY_REQUESTS,
            HostError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = Json(json!({ "error": self.0.to_string() }));
        (status, body).into_response()
    }
}
