//! Principal-bound, bounded legacy sessions. Session ids never grant authority.
//! The task-local is used ONLY at creation within the current HTTP future; tool
//! handlers always read their own request Parts and never a session snapshot.
use super::{MAX_SESSIONS, RequestAccess, error_response};
use axum::{extract::Request, middleware::Next, response::Response};
use dutkit_protocol::{ErrorCode, Id};
use rmcp::{
    model::{ClientJsonRpcMessage, ServerJsonRpcMessage},
    transport::streamable_http_server::session::{
        EventStream, SessionId, SessionManager,
        local::{LocalSessionManager, LocalSessionManagerError},
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

tokio::task_local! { static CREATOR: Id; }
struct Binding {
    principal: Id,
    _capacity: OwnedSemaphorePermit,
}

pub(super) struct BoundSessions {
    inner: LocalSessionManager,
    owners: Mutex<HashMap<SessionId, Binding>>,
    capacity: Arc<Semaphore>,
}
pub(super) type Bindings = Arc<BoundSessions>;
impl BoundSessions {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: LocalSessionManager::default(),
            owners: Mutex::new(HashMap::new()),
            capacity: Arc::new(Semaphore::new(MAX_SESSIONS)),
        })
    }
    pub async fn run(&self, request: Request, access: RequestAccess, next: Next) -> Response {
        let session_headers = request.headers().get_all("mcp-session-id");
        if session_headers.iter().count() > 1 {
            return error_response(ErrorCode::InvalidArgument, access.request_id);
        }
        if let Some(session) = session_headers.iter().next() {
            let allowed = session
                .to_str()
                .ok()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .is_some_and(|session| {
                    self.owners
                        .lock()
                        .ok()
                        .and_then(|owners| {
                            owners
                                .iter()
                                .find(|(id, _)| id.as_ref() == session)
                                .map(|(_, binding)| binding.principal == access.principal_id)
                        })
                        .unwrap_or(false)
                });
            if !allowed {
                return error_response(ErrorCode::NotFound, access.request_id);
            }
        } else if request.method() == axum::http::Method::POST
            && self.capacity.available_permits() == 0
        {
            return error_response(ErrorCode::RateLimited, access.request_id);
        }
        CREATOR.scope(access.principal_id, next.run(request)).await
    }
}

#[derive(Debug)]
pub(super) enum SessionError {
    Denied,
    Capacity,
    Local(LocalSessionManagerError),
}
impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MCP session unavailable")
    }
}
impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Local(error) => Some(error),
            _ => None,
        }
    }
}
impl From<LocalSessionManagerError> for SessionError {
    fn from(e: LocalSessionManagerError) -> Self {
        Self::Local(e)
    }
}

// The SDK's boxed EventStream alias preserves its exact Send + Sync bounds
// without adding a separate Stream-trait dependency just for forwarding.
#[allow(refining_impl_trait)]
impl SessionManager for BoundSessions {
    type Error = SessionError;
    type Transport = <LocalSessionManager as SessionManager>::Transport;
    async fn create_session(&self) -> Result<(SessionId, Self::Transport), Self::Error> {
        let principal = CREATOR
            .try_with(Clone::clone)
            .map_err(|_| SessionError::Denied)?;
        let permit = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| SessionError::Capacity)?;
        // A poisoned binding map must fail before allocating SDK state.
        drop(self.owners.lock().map_err(|_| SessionError::Denied)?);
        let (id, transport) = self.inner.create_session().await?;
        // No await between SDK allocation and binding; a canceled initialize
        // cannot escape the cap. SDK worker shutdown calls our close_session.
        self.owners
            .lock()
            .map_err(|_| SessionError::Denied)?
            .insert(
                id.clone(),
                Binding {
                    principal,
                    _capacity: permit,
                },
            );
        Ok((id, transport))
    }
    async fn initialize_session(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<ServerJsonRpcMessage, Self::Error> {
        Ok(self.inner.initialize_session(id, message).await?)
    }
    async fn has_session(&self, id: &SessionId) -> Result<bool, Self::Error> {
        Ok(self.inner.has_session(id).await?)
    }
    async fn close_session(&self, id: &SessionId) -> Result<(), Self::Error> {
        // Keep capacity charged until the SDK has actually closed the worker,
        // not merely until its routing owner has been removed. No lock spans
        // the await, and the removed binding is never restored on failure.
        let binding = self
            .owners
            .lock()
            .map_err(|_| SessionError::Denied)?
            .remove(id);
        let result = self.inner.close_session(id).await;
        drop(binding);
        Ok(result?)
    }
    async fn create_stream(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<EventStream, Self::Error> {
        Ok(Box::pin(self.inner.create_stream(id, message).await?))
    }
    async fn accept_message(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<(), Self::Error> {
        Ok(self.inner.accept_message(id, message).await?)
    }
    async fn create_standalone_stream(&self, id: &SessionId) -> Result<EventStream, Self::Error> {
        Ok(Box::pin(self.inner.create_standalone_stream(id).await?))
    }
    async fn resume(
        &self,
        id: &SessionId,
        last_event_id: String,
    ) -> Result<EventStream, Self::Error> {
        Ok(Box::pin(self.inner.resume(id, last_event_id).await?))
    }
}
