use super::{
    Application, RequestAccess, error_response, http_status,
    service::{EmptyInput, ListInput},
};
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{MatchedPath, Path, Query, Request, State},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use dutkit_protocol::{ErrorCode, Id, ReadLimit};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct LogsQuery {
    lease_id: Id,
    cursor: Option<Id>,
    #[serde(default)]
    limit_bytes: ReadLimit,
}

pub(super) fn routes(stand_mode: bool) -> Router<Application> {
    let routes = Router::new()
        .route("/api/v1/health", get(handle))
        .route("/api/v1/devices", get(handle))
        .route("/api/v1/devices/{id}", get(handle))
        .route("/api/v1/devices/{id}/logs", get(handle))
        .route("/api/v1/devices/{id}/debug-status", get(handle))
        .route("/api/v1/uart/test-exchange", post(handle))
        .route("/api/v1/leases", post(handle))
        .route("/api/v1/leases/{id}/renew", post(handle))
        .route("/api/v1/leases/{id}", delete(handle))
        .route("/api/v1/jobs/{id}", get(handle))
        .route("/api/v1/jobs/{id}/cancel", post(handle))
        .route("/api/v1/openapi.json", get(handle));
    if stand_mode {
        routes
            .route("/api/v1/stands", get(handle))
            .route("/api/v1/stands/{id}/lease", get(handle))
            .route("/api/v1/stand-leases", post(handle))
            .route("/api/v1/stand-leases/{id}/renew", post(handle))
            .route(
                "/api/v1/stand-leases/{lease_id}/uart/{device_id}",
                get(super::uart::upgrade),
            )
            .route("/api/v1/stand-leases/{id}", get(handle).delete(handle))
    } else {
        routes
    }
}

async fn handle(State(app): State<Application>, request: Request) -> Response {
    let access = request
        .extensions()
        .get::<RequestAccess>()
        .expect("guarded route")
        .clone();
    let request_id = access.request_id.clone();
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .expect("registered route")
        .clone();
    let path = path.as_str();
    let query = if path == "/api/v1/devices/{id}/logs" {
        Query::<LogsQuery>::try_from_uri(request.uri()).map(|q| json!(q.0))
    } else if path == "/api/v1/devices" {
        Query::<ListInput>::try_from_uri(request.uri()).map(|q| json!({"kind":q.kind}))
    } else {
        Query::<EmptyInput>::try_from_uri(request.uri()).map(|_| json!({}))
    };
    let query = match query {
        Ok(value) => value,
        Err(_) => return error_response(ErrorCode::InvalidArgument, request_id),
    };
    let (mut parts, body) = request.into_parts();
    // Path rejects malformed encodings; Id validation stays in the shared service.
    use axum::extract::FromRequestParts;
    let params = Path::<HashMap<String, String>>::from_request_parts(&mut parts, &()).await;
    let params = match params {
        Ok(params) => params.0,
        Err(_) => return error_response(ErrorCode::InvalidArgument, request_id),
    };
    let bytes = match to_bytes(body, super::MAX_REQUEST_BYTES).await {
        Ok(b) => b,
        Err(_) => return error_response(ErrorCode::InvalidArgument, request_id),
    };
    let is_body_route = matches!(
        path,
        "/api/v1/leases"
            | "/api/v1/stand-leases"
            | "/api/v1/leases/{id}/renew"
            | "/api/v1/stand-leases/{id}/renew"
            | "/api/v1/uart/test-exchange"
    );
    let mut args = if is_body_route {
        let json_content = parts
            .headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
            });
        if !json_content {
            return error_response(ErrorCode::InvalidArgument, request_id);
        }
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => return error_response(ErrorCode::InvalidArgument, request_id),
        }
    } else {
        if !bytes.is_empty() {
            return error_response(ErrorCode::InvalidArgument, request_id);
        }
        query
    };
    let operation = match path {
        "/api/v1/openapi.json" => {
            return Json(super::openapi::document(app.stand_mode)).into_response();
        }
        "/api/v1/health" => "lab_health",
        "/api/v1/devices" => "lab_list_devices",
        "/api/v1/leases" => "lab_acquire",
        "/api/v1/stands" => "lab_list_stands",
        "/api/v1/stand-leases" => "lab_stand_acquire",
        "/api/v1/uart/test-exchange" => "uart_test_exchange",
        _ => {
            let Some(id) = params.get("id") else {
                return error_response(ErrorCode::InvalidArgument, request_id);
            };
            let (operation, key) = match path {
                "/api/v1/devices/{id}/debug-status" => ("debug_status", "device_id"),
                "/api/v1/devices/{id}/logs" => ("uart_read_logs", "device_id"),
                "/api/v1/devices/{id}" => ("lab_get_device", "device_id"),
                "/api/v1/stands/{id}/lease" => ("lab_stand_current_lease", "stand_id"),
                "/api/v1/stand-leases/{id}/renew" => ("lab_stand_renew", "lease_id"),
                "/api/v1/stand-leases/{id}" if parts.method == axum::http::Method::DELETE => {
                    ("lab_stand_release", "lease_id")
                }
                "/api/v1/stand-leases/{id}" => ("lab_stand_lease_get", "lease_id"),
                "/api/v1/leases/{id}/renew" => ("lab_renew", "lease_id"),
                "/api/v1/leases/{id}" => ("lab_release", "lease_id"),
                "/api/v1/jobs/{id}/cancel" => ("job_cancel", "job_id"),
                "/api/v1/jobs/{id}" => ("job_status", "job_id"),
                _ => return error_response(ErrorCode::NotFound, request_id),
            };
            // A body cannot assert a different path id (nor silently be overwritten).
            if args.get(key).is_some() {
                return error_response(ErrorCode::InvalidArgument, request_id);
            }
            args[key] = json!(id);
            operation
        }
    };
    let envelope = app.dispatch(&access, operation, args).await;
    let status = envelope
        .error_code()
        .map(http_status)
        .unwrap_or(axum::http::StatusCode::OK);
    (status, Json(envelope)).into_response()
}

pub(super) async fn not_found(request: Request) -> Response {
    fallback(request, ErrorCode::NotFound, None)
}
pub(super) async fn method_not_allowed(request: Request) -> Response {
    fallback(
        request,
        ErrorCode::InvalidArgument,
        Some(axum::http::StatusCode::METHOD_NOT_ALLOWED),
    )
}
fn fallback(request: Request, code: ErrorCode, status: Option<axum::http::StatusCode>) -> Response {
    let id = request
        .extensions()
        .get::<RequestAccess>()
        .map(|a| a.request_id.clone())
        .unwrap_or_else(|| Id::try_from("unauthenticated".to_owned()).expect("fixed id"));
    let mut response = error_response(code, id);
    if let Some(status) = status {
        *response.status_mut() = status;
    }
    response
}
