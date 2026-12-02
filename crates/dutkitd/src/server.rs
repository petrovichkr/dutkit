//! Local mock-only HTTP/MCP server. Never owns physical adapters or OS services.
use crate::{
    api::{self, Application},
    http_auth::{HttpAuth, checked_host},
    startup::{PreparedGateway, StartupPaths},
    worker::WorkerReport,
};
use std::{collections::BTreeSet, fmt, future::Future, net::SocketAddr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerError;
impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mock gateway could not start or shut down safely")
    }
}
impl std::error::Error for ServerError {}

pub struct GatewayServer {
    prepared: PreparedGateway,
    auth: HttpAuth,
}
impl GatewayServer {
    pub async fn bind(
        paths: &StartupPaths,
        port: Option<u16>,
        allowed_hosts: Vec<String>,
    ) -> Result<Self, ServerError> {
        let mut hosts = BTreeSet::new();
        for host in allowed_hosts {
            hosts.insert(checked_host(&host).ok_or(ServerError)?);
        }
        let prepared = PreparedGateway::prepare(paths, port)
            .await
            .map_err(|_| ServerError)?;
        let address = prepared.address().map_err(|_| ServerError)?;
        for host in [address.to_string(), format!("localhost:{}", address.port())] {
            hosts.insert(host);
        }
        let factory = prepared.client_factory().map_err(|_| ServerError)?;
        let auth =
            HttpAuth::new(prepared.credentials.clone(), factory, hosts).map_err(|_| ServerError)?;
        Ok(Self { prepared, auth })
    }
    pub fn address(&self) -> Result<SocketAddr, ServerError> {
        self.prepared.address().map_err(|_| ServerError)
    }
    pub async fn run(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<WorkerReport, ServerError> {
        let PreparedGateway {
            listener,
            worker,
            credentials: _,
            clock,
        } = self.prepared;
        let (router, stop_mcp) = api::router(Application::new(clock));
        let app = self.auth.protect(router);
        let serve = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                shutdown.await;
                stop_mcp();
            })
            .await;
        let report = worker.shutdown().await.map_err(|_| ServerError)?;
        serve.map_err(|_| ServerError)?;
        Ok(report)
    }
}
