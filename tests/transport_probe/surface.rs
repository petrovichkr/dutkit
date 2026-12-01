//! Trusted test fixture only: never mount this router from a product binary.
//! Synthetic credentials and projections are not provisioning or public DTOs.
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Extension, Path, Request, State},
    http::{StatusCode, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use dutkit_core::{
    gateway::{Availability, DeviceView},
    storage::JournalError,
};
use dutkit_protocol::{AcquireRequest, DeviceKind, ErrorCode, Id, TtlSeconds};
use dutkitd::worker::{AuthenticatedClient, WorkerError};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListResourceTemplatesResult,
        ListResourcesResult, ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams,
        ReadResourceResponse, ReadResourceResult, Resource, ResourceContents, ResourceTemplate,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::oneshot;

pub(super) struct DispatchPause {
    pub reached: oneshot::Sender<()>,
    pub resume: oneshot::Receiver<()>,
}

#[derive(Clone)]
struct TrustedRequest {
    client: AuthenticatedClient,
    request_id: Id,
}

#[derive(Clone)]
pub(super) struct ProbeState {
    pub clients: Arc<RwLock<BTreeMap<String, AuthenticatedClient>>>,
    pub dispatches: Arc<Mutex<BTreeMap<String, u64>>>,
    pub sequence: Arc<AtomicU64>,
    pub suppress_next_response: Arc<AtomicBool>,
    pub pause_next_tool: Arc<Mutex<Option<DispatchPause>>>,
    pub authority: String,
}

pub(super) fn router(state: ProbeState) -> (Router, impl FnOnce() + Send + 'static) {
    let mut config = StreamableHttpServerConfig::default()
        .with_allowed_hosts([state.authority.clone()])
        .enforce_origin_validation()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    config.max_request_body_bytes = 16 * 1024;
    let shutdown = config.cancellation_token.clone();
    let mcp_state = state.clone();
    let service = StreamableHttpService::new(
        move || Ok(McpProbe(mcp_state.clone())),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let router = Router::new()
        .route("/probe/{operation}", post(http_operation))
        .nest_service("/mcp", service)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .with_state(state);
    (router, move || shutdown.cancel())
}

// Every method goes through this layer, including methods unsupported by MCP.
// No cookies, proxy headers, owner arguments, or MCP peer state grant authority.
async fn authenticate(
    State(state): State<ProbeState>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let client = if headers.get_all("authorization").iter().count() == 1 {
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .and_then(|key| state.clients.read().unwrap().get(key).cloned())
    } else {
        None
    };
    let Some(client) = client else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(error_envelope(ErrorCode::Unauthorized, "rejected")),
        )
            .into_response();
    };
    if headers.get_all("host").iter().count() != 1
        || headers.get("host").and_then(|value| value.to_str().ok())
            != Some(state.authority.as_str())
        || headers.contains_key("origin")
    {
        return (
            StatusCode::FORBIDDEN,
            Json(error_envelope(ErrorCode::Forbidden, "rejected")),
        )
            .into_response();
    }
    let request_id = id(&format!(
        "probe-{}",
        state.sequence.fetch_add(1, Ordering::SeqCst)
    ));
    // Validate the bound client's current credential even for unsupported methods.
    // This read-only seam avoids handing authority/credentials to a handler.
    if let Err(error) = client.list_devices(request_id.clone(), None).await {
        let code = worker_error(error);
        let status = if code == ErrorCode::Unauthorized {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        return (status, Json(error_envelope(code, request_id.as_str()))).into_response();
    }
    request
        .extensions_mut()
        .insert(TrustedRequest { client, request_id });
    let response = next.run(request).await;
    // Test-owned failure injection AFTER dispatch, never a production handler.
    if state.suppress_next_response.swap(false, Ordering::SeqCst) {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    } else {
        response
    }
}

pub(super) fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}

fn error_envelope(code: ErrorCode, request_id: &str) -> Value {
    json!({"ok":false,"request_id":request_id,"error":{"code":code,"message":code.to_string(),"retryable":false}})
}
fn worker_error(error: WorkerError) -> ErrorCode {
    match error {
        WorkerError::Core(JournalError::Domain(code)) | WorkerError::ReadFailed { code, .. } => {
            code
        }
        // Never leak DB details or turn infrastructure uncertainty into replay permission.
        _ => ErrorCode::OutcomeUnknown,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListInput {
    kind: Option<DeviceKind>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceInput {
    device_id: Id,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaseInput {
    lease_id: Id,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenewInput {
    lease_id: Id,
    ttl_seconds: TtlSeconds,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobInput {
    job_id: Id,
}
fn parse<T: DeserializeOwned>(args: Value) -> Result<T, ErrorCode> {
    serde_json::from_value(args).map_err(|_| ErrorCode::InvalidArgument)
}
fn device_value(view: DeviceView) -> Value {
    let availability = match view.availability {
        Availability::Offline => "offline",
        Availability::Ready => "ready",
        Availability::Faulted => "faulted",
    };
    json!({"device_id":view.device_id,"kind":view.kind,"capabilities":view.capabilities,
        "availability":availability,"leased":view.leased,"executing":view.executing,
        "reconciliation_required":view.reconciliation_required})
}

impl ProbeState {
    async fn dispatch(&self, trusted: &TrustedRequest, name: &str, args: Value) -> Value {
        let result = self.execute(trusted, name, args).await;
        match result {
            Ok(data) => json!({"ok":true,"request_id":trusted.request_id,"data":data}),
            Err(code) => error_envelope(code, trusted.request_id.as_str()),
        }
    }
    fn count(&self, name: &str) {
        *self
            .dispatches
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_default() += 1;
    }
    async fn execute(
        &self,
        trusted: &TrustedRequest,
        name: &str,
        args: Value,
    ) -> Result<Value, ErrorCode> {
        let ctx = trusted.request_id.clone();
        match name {
            "lab_list_devices" => {
                let input: ListInput = parse(args)?;
                self.count(name);
                let views = trusted
                    .client
                    .list_devices(ctx, input.kind)
                    .await
                    .map_err(worker_error)?;
                Ok(Value::Array(views.into_iter().map(device_value).collect()))
            }
            "lab_get_device" => {
                let input: DeviceInput = parse(args)?;
                self.count(name);
                trusted
                    .client
                    .get_device(ctx, input.device_id)
                    .await
                    .map(device_value)
                    .map_err(worker_error)
            }
            "lab_acquire" => {
                let input: AcquireRequest = parse(args)?;
                self.count(name);
                let lease = trusted
                    .client
                    .acquire(ctx, input)
                    .await
                    .map_err(worker_error)?;
                Ok(json!({"lease_id":lease.lease_id}))
            }
            "lab_renew" => {
                let input: RenewInput = parse(args)?;
                self.count(name);
                let lease = trusted
                    .client
                    .renew(ctx, input.lease_id, input.ttl_seconds)
                    .await
                    .map_err(worker_error)?;
                Ok(json!({"lease_id":lease.lease_id}))
            }
            "lab_release" => {
                let input: LeaseInput = parse(args)?;
                self.count(name);
                trusted
                    .client
                    .release(ctx, input.lease_id)
                    .await
                    .map_err(worker_error)?;
                Ok(json!({}))
            }
            "job_status" => {
                let input: JobInput = parse(args)?;
                self.count(name);
                let job = trusted
                    .client
                    .job(ctx, input.job_id)
                    .await
                    .map_err(worker_error)?;
                // This deliberately small test projection is NOT a public Job DTO.
                Ok(json!({"job_id":job.id,"device_id":job.device_id}))
            }
            "job_cancel" => {
                let input: JobInput = parse(args)?;
                self.count(name);
                trusted
                    .client
                    .cancel(ctx, input.job_id)
                    .await
                    .map_err(worker_error)?;
                Ok(json!({}))
            }
            _ => Err(ErrorCode::NotFound),
        }
    }
}

async fn http_operation(
    State(state): State<ProbeState>,
    Extension(trusted): Extension<TrustedRequest>,
    Path(operation): Path<String>,
    body: Bytes,
) -> Response {
    let args = match serde_json::from_slice(&body) {
        Ok(args) => args,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(error_envelope(
                    ErrorCode::InvalidArgument,
                    trusted.request_id.as_str(),
                )),
            )
                .into_response();
        }
    };
    let value = state.dispatch(&trusted, &operation, args).await;
    let status = match value["error"]["code"].as_str() {
        None => StatusCode::OK,
        Some("FORBIDDEN") => StatusCode::FORBIDDEN,
        Some("INVALID_ARGUMENT") => StatusCode::BAD_REQUEST,
        Some("NOT_FOUND") => StatusCode::NOT_FOUND,
        Some("BUSY") => StatusCode::CONFLICT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    (status, Json(value)).into_response()
}

#[derive(Clone)]
struct McpProbe(ProbeState);

fn trusted(context: &RequestContext<RoleServer>) -> Result<TrustedRequest, ErrorData> {
    context
        .extensions
        .get::<Parts>()
        .and_then(|parts| parts.extensions.get::<TrustedRequest>())
        .cloned()
        .ok_or_else(|| ErrorData::invalid_request("trusted test context missing", None))
}

impl ServerHandler for McpProbe {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_instructions("Internal mock transport probe only; not a DutKit product endpoint")
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        trusted(&context)?;
        Ok(ListToolsResult::with_all_items(tool_definitions()))
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // Deliberately use the owned current request context after an await.
        tokio::task::yield_now().await;
        let ctx = trusted(&context)?;
        // Test-local synchronization only, never selected by wire arguments.
        let pause = self.0.pause_next_tool.lock().unwrap().take();
        if let Some(pause) = pause {
            let _ = pause.reached.send(());
            let _ = pause.resume.await;
        }
        let value = self
            .0
            .dispatch(
                &ctx,
                &request.name,
                Value::Object(request.arguments.unwrap_or_default()),
            )
            .await;
        let result = if value["ok"] == true {
            CallToolResult::structured(value)
        } else {
            CallToolResult::structured_error(value)
        };
        Ok(result.into())
    }
    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let ctx = trusted(&context)?;
        ctx.client
            .list_devices(ctx.request_id.clone(), None)
            .await
            .map_err(|_| ErrorData::invalid_request("resource access denied", None))?;
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new("lab://devices", "Mock inventory"),
            Resource::new("lab://capabilities", "Mock capabilities"),
        ]))
    }
    async fn list_resource_templates(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        trusted(&context)?;
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            ResourceTemplate::new("lab://jobs/{job_id}", "Owned mock job"),
        ]))
    }
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        tokio::task::yield_now().await;
        let ctx = trusted(&context)?;
        let value = match request.uri.as_str() {
            "lab://devices" => self.0.dispatch(&ctx, "lab_list_devices", json!({})).await,
            "lab://capabilities" => {
                let mut value = self.0.dispatch(&ctx, "lab_list_devices", json!({})).await;
                if let Some(devices) = value["data"].as_array() {
                    value["data"] = Value::Array(devices.iter().map(|device| json!({
                        "device_id":device["device_id"], "capabilities":device["capabilities"]
                    })).collect());
                }
                value
            }
            uri if uri.starts_with("lab://jobs/") => {
                self.0
                    .dispatch(&ctx, "job_status", json!({"job_id":&uri[11..]}))
                    .await
            }
            _ => error_envelope(ErrorCode::NotFound, ctx.request_id.as_str()),
        };
        Ok(
            ReadResourceResult::new(vec![ResourceContents::text(value.to_string(), request.uri)])
                .into(),
        )
    }
}

fn tool_definitions() -> Vec<Tool> {
    let identifier =
        json!({"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_-]+$"});
    let ttl = json!({"type":"integer","minimum":15,"maximum":600});
    [
        ("lab_list_devices", json!({"kind":{"type":"string","enum":["uart","debug_probe","usb"]}}), json!([])),
        ("lab_get_device", json!({"device_id":identifier}), json!(["device_id"])),
        ("lab_acquire", json!({"device_id":identifier,"ttl_seconds":ttl}), json!(["device_id"])),
        ("lab_renew", json!({"lease_id":identifier,"ttl_seconds":ttl}), json!(["lease_id","ttl_seconds"])),
        ("lab_release", json!({"lease_id":identifier}), json!(["lease_id"])),
        ("job_status", json!({"job_id":identifier}), json!(["job_id"])),
        ("job_cancel", json!({"job_id":identifier}), json!(["job_id"])),
    ].into_iter().map(|(name, properties, required)| {
        let schema = json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        Tool::new(name, "Internal mock-only compatibility probe", schema.as_object().unwrap().clone())
    }).collect()
}
