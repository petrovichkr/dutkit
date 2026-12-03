//! Product HTTP and official MCP adapters over the same credential-bound service.
//! The caller must enforce Host/Origin and install RequestAccess from trusted
//! authentication middleware. No authentication provider or local control lives here.
mod http;
mod mcp;
mod openapi;
mod service;
mod sessions;
mod uart;

use crate::worker::AuthenticatedClient;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use dutkit_core::clock::MonotonicClock;
use dutkit_protocol::{ApiResponse, ErrorCode, Id};
use std::sync::Arc;
use tokio::sync::Semaphore;

/// Construct only after authenticating the current HTTP request. Principal is
/// used for session isolation, never to assert worker authorization or job owner.
#[derive(Clone, Debug)]
pub struct RequestAccess {
    pub client: AuthenticatedClient,
    pub principal_id: Id,
    pub request_id: Id,
}

#[derive(Clone)]
pub struct Application {
    clock: MonotonicClock,
    stand_mode: bool,
}
impl Application {
    /// Must be cloned from the same clock passed to the owning worker.
    pub fn new(clock: MonotonicClock) -> Self {
        Self {
            clock,
            stand_mode: false,
        }
    }

    pub(crate) fn with_stand_mode(mut self, stand_mode: bool) -> Self {
        self.stand_mode = stand_mode;
        self
    }
}

pub const MAX_REQUEST_BYTES: usize = 65_536;
pub const MAX_SESSIONS: usize = 64;

/// Returns the product router and a shutdown callback which terminates MCP/SSE.
/// Add outer authentication/Host/Origin middleware before serving this router.
pub fn router(application: Application) -> (Router, impl FnOnce() + Send + 'static) {
    let (mcp, sessions, shutdown) = mcp::service(application.clone());
    let guard = Guard {
        sessions,
        concurrent: Arc::new(Semaphore::new(64)),
    };
    let router = http::routes(application.stand_mode)
        .route_service("/mcp", mcp)
        .fallback(http::not_found)
        .method_not_allowed_fallback(http::method_not_allowed)
        .with_state(application)
        .layer(middleware::from_fn_with_state(guard, protect));
    (router, shutdown)
}

#[derive(Clone)]
struct Guard {
    sessions: sessions::Bindings,
    concurrent: Arc<Semaphore>,
}

async fn protect(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let Some(access) = request.extensions().get::<RequestAccess>().cloned() else {
        return error_response(
            ErrorCode::Unauthorized,
            Id::try_from("unauthenticated".to_owned()).expect("fixed identifier"),
        );
    };
    let Ok(_permit) = guard.concurrent.try_acquire() else {
        return error_response(ErrorCode::RateLimited, access.request_id);
    };
    // Every request, including discovery, SSE and DELETE, revalidates the bound
    // credential in the worker. Operations additionally revalidate at dispatch.
    if let Err(error) = access
        .client
        .list_devices(access.request_id.clone(), None)
        .await
    {
        return error_response(service::worker_error(error), access.request_id);
    }
    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            let mut response = error_response(ErrorCode::InvalidArgument, access.request_id);
            *response.status_mut() = axum::http::StatusCode::PAYLOAD_TOO_LARGE;
            return response;
        }
    };
    let request = Request::from_parts(parts, Body::from(bytes));
    if request.uri().path() == "/mcp" {
        guard.sessions.run(request, access, next).await
    } else {
        next.run(request).await
    }
}

pub fn error_response(code: ErrorCode, request_id: Id) -> Response {
    (
        http_status(code),
        Json(ApiResponse::<()>::failure(request_id, code)),
    )
        .into_response()
}

pub fn http_status(code: ErrorCode) -> axum::http::StatusCode {
    use axum::http::StatusCode as S;
    match code {
        ErrorCode::Unauthorized => S::UNAUTHORIZED,
        ErrorCode::Forbidden | ErrorCode::ApprovalRequired => S::FORBIDDEN,
        ErrorCode::NotFound => S::NOT_FOUND,
        ErrorCode::Busy | ErrorCode::LeaseExpired | ErrorCode::IdentityChanged => S::CONFLICT,
        ErrorCode::InvalidArgument => S::BAD_REQUEST,
        ErrorCode::RateLimited => S::TOO_MANY_REQUESTS,
        ErrorCode::Timeout => S::GATEWAY_TIMEOUT,
        ErrorCode::DeviceOffline | ErrorCode::OutcomeUnknown => S::SERVICE_UNAVAILABLE,
    }
}
