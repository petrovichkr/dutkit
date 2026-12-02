//! Trusted HTTP authentication boundary. Only RequestAccess crosses into handlers.
use crate::{
    api::RequestAccess, auth::AuthError, auth_file::FileCredentialProvider, worker::ClientFactory,
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use dutkit_protocol::{ApiResponse, ErrorCode, Id};
use std::{
    collections::BTreeSet,
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub(crate) struct HttpAuth {
    credentials: Arc<FileCredentialProvider>,
    factory: ClientFactory,
    hosts: Arc<BTreeSet<String>>,
    prefix: Arc<str>,
    sequence: Arc<AtomicU64>,
    pending: Arc<Semaphore>,
}

pub(crate) fn checked_host(value: &str) -> Option<String> {
    let authority = value.parse::<axum::http::uri::Authority>().ok()?;
    if value.contains('@') || authority.port_u16().is_none_or(|port| port == 0) {
        return None;
    }
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if !host.eq_ignore_ascii_case("localhost")
        && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    {
        return None;
    }
    Some(value.to_ascii_lowercase())
}

impl HttpAuth {
    pub(crate) fn new(
        credentials: Arc<FileCredentialProvider>,
        factory: ClientFactory,
        hosts: BTreeSet<String>,
    ) -> Result<Self, ()> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| ())?;
        let prefix: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            credentials,
            factory,
            hosts: Arc::new(hosts),
            prefix: prefix.into(),
            sequence: Arc::new(AtomicU64::new(1)),
            pending: Arc::new(Semaphore::new(64)),
        })
    }
    pub(crate) fn protect(self, router: Router) -> Router {
        router.layer(middleware::from_fn_with_state(self, authenticate))
    }
    fn request_id(&self) -> Option<Id> {
        let sequence = self
            .sequence
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
            .ok()?;
        Id::try_from(format!("req-{}-{sequence}", self.prefix)).ok()
    }
}

fn error(status: StatusCode, request: Id, code: ErrorCode) -> Response {
    (status, Json(ApiResponse::<()>::failure(request, code))).into_response()
}

async fn authenticate(State(state): State<HttpAuth>, mut request: Request, next: Next) -> Response {
    let Some(request_id) = state.request_id() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let headers = request.headers();
    if headers.get_all("host").iter().count() != 1
        || !headers
            .get("host")
            .and_then(|v| v.to_str().ok())
            .and_then(checked_host)
            .is_some_and(|host| state.hosts.contains(&host))
        || headers.contains_key("origin")
    {
        return error(StatusCode::FORBIDDEN, request_id, ErrorCode::Forbidden);
    }
    let bearer = if headers.get_all("authorization").iter().count() == 1 {
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                let (scheme, token) = v.split_once(' ')?;
                (scheme.eq_ignore_ascii_case("bearer")
                    && token.len() == 64
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
                .then(|| token.to_owned())
            })
    } else {
        None
    };
    let Some(bearer) = bearer else {
        return error(
            StatusCode::UNAUTHORIZED,
            request_id,
            ErrorCode::Unauthorized,
        );
    };
    let Ok(_permit) = state.pending.clone().try_acquire_owned() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            request_id,
            ErrorCode::RateLimited,
        );
    };
    let factory = state.factory.clone();
    let credentials = state.credentials.clone();
    // Filesystem reads and authority updates never run on the Tokio executor.
    // Re-reading each request prevents existing connections caching old policy.
    let identity = tokio::task::spawn_blocking(move || {
        credentials
            .reload()
            .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, ErrorCode::OutcomeUnknown))?;
        let credential = credentials
            .resolver()
            .resolve(&bearer)
            .map_err(auth_error)?;
        let principal = credentials
            .authenticator()
            .principal(&credential)
            .map_err(auth_error)?;
        let client = factory
            .bind(credential)
            .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, ErrorCode::OutcomeUnknown))?;
        Ok::<_, (StatusCode, ErrorCode)>((client, principal))
    })
    .await;
    let (client, principal_id) = match identity {
        Ok(Ok(identity)) => identity,
        Ok(Err((status, code))) => return error(status, request_id, code),
        Err(_) => {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                request_id,
                ErrorCode::OutcomeUnknown,
            );
        }
    };
    request.extensions_mut().insert(RequestAccess {
        client,
        principal_id,
        request_id: request_id.clone(),
    });
    let mutating = request.method() != Method::GET && request.method() != Method::HEAD;
    match tokio::time::timeout(Duration::from_secs(10), next.run(request)).await {
        Ok(response) => response,
        Err(_) => error(
            StatusCode::GATEWAY_TIMEOUT,
            request_id,
            if mutating {
                ErrorCode::OutcomeUnknown
            } else {
                ErrorCode::Timeout
            },
        ),
    }
}

fn auth_error(error: AuthError) -> (StatusCode, ErrorCode) {
    match error {
        AuthError::Unauthorized => (StatusCode::UNAUTHORIZED, ErrorCode::Unauthorized),
        AuthError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, ErrorCode::OutcomeUnknown),
    }
}
