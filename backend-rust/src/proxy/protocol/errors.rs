//! Erros de protocolo — port das funções de erro de
//! `backend/proxy/protocol.ts`.

use crate::proxy::errors::UpstreamError;
use serde_json::json;

pub fn normalize_status(status: i64) -> i64 {
    if status == 529 {
        return 503;
    }
    if status == 499 {
        return 499;
    }
    if status < 400 || status > 599 {
        return 502;
    }
    status
}

pub fn error_type(status: i64) -> &'static str {
    match normalize_status(status) {
        400 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        422 => "invalid_request_error",
        429 => "rate_limit_error",
        503 => "overloaded_error",
        504 => "timeout_error",
        _ => "api_error",
    }
}

pub fn error_response_body(claude: bool, status: i64, message: &str) -> (i64, serde_json::Value) {
    let code = normalize_status(status);
    let error = json!({"type": error_type(code), "message": message});
    let body = if claude {
        json!({"type": "error", "error": error})
    } else {
        json!({"error": error})
    };
    (code, body)
}

pub fn error_frame(claude: bool, status: i64, message: &str) -> String {
    let code = normalize_status(status);
    let ty = error_type(code);
    let first_line = message.split('\n').next().unwrap_or("");
    if claude {
        format!(
            "event: error\ndata: {}\n\n",
            json!({"type": "error", "error": {"type": ty, "message": first_line}})
        )
    } else {
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"error": {"type": ty, "message": first_line}})
        )
    }
}

pub fn error_frame_from_error(claude: bool, error: &UpstreamError) -> String {
    error_frame(claude, error.status(), error.message())
}

pub fn failure_headers(error: &UpstreamError, gate_retry_after: impl Fn() -> i64) -> Option<Vec<(String, String)>> {
    if ![429, 503, 529].contains(&error.status()) {
        return None;
    }
    let value = error
        .header("retry-after")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| gate_retry_after().to_string());
    Some(vec![("retry-after".to_string(), value)])
}

pub fn stream_headers() -> Vec<(String, String)> {
    vec![
        ("content-type".to_string(), "text/event-stream".to_string()),
        ("cache-control".to_string(), "no-cache".to_string()),
        ("x-accel-buffering".to_string(), "no".to_string()),
    ]
}

pub fn stream_failure_body(claude: bool, status: i64, message: &str) -> String {
    error_frame(claude, status, message)
}
