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
    operator: Option<crate::operator_socket::OperatorSocket>,
}
impl GatewayServer {
    pub async fn bind(
        paths: &StartupPaths,
        port: Option<u16>,
        allowed_hosts: Vec<String>,
    ) -> Result<Self, ServerError> {
        Self::bind_with_operator(paths, port, allowed_hosts, None).await
    }

    /// Optional local-only recovery endpoint. Never advertised in HTTP/MCP.
    pub async fn bind_with_operator(
        paths: &StartupPaths,
        port: Option<u16>,
        allowed_hosts: Vec<String>,
        operator_policy: Option<&std::path::Path>,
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
        let operator = if let Some(policy) = operator_policy {
            match crate::operator_socket::OperatorSocket::bind(
                &paths.runtime_dir,
                policy,
                prepared.worker.control(),
            )
            .await
            {
                Ok(operator) => Some(operator),
                Err(_) => {
                    let _ = prepared.shutdown().await;
                    return Err(ServerError);
                }
            }
        } else {
            None
        };
        Ok(Self {
            prepared,
            auth,
            operator,
        })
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
            stand_mode,
        } = self.prepared;
        let (router, stop_mcp) = api::router(Application::new(clock).with_stand_mode(stand_mode));
        let app = self.auth.protect(router);
        let (stop_operator, wait_operator) = tokio::sync::oneshot::channel();
        let mut operator = self.operator.map(|operator| {
            tokio::spawn(operator.run(async {
                let _ = wait_operator.await;
            }))
        });
        let (operator_failed, failure_signal) = tokio::sync::oneshot::channel();
        // A failed local endpoint must not leave the advertised gateway running
        // without its recovery channel. Join task is owned and drained below.
        let operator_watch = tokio::spawn(async move {
            if let Some(task) = operator.take() {
                let result = task.await;
                if !matches!(result, Ok(Ok(()))) {
                    let _ = operator_failed.send(());
                    return false;
                }
            }
            true
        });
        let serve = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                tokio::select! { _ = shutdown => {}, Ok(()) = failure_signal => {} }
                stop_mcp();
                let _ = stop_operator.send(());
            })
            .await;
        let local_ok = operator_watch.await.map_err(|_| ServerError)?;
        let report = worker.shutdown().await.map_err(|_| ServerError)?;
        serve.map_err(|_| ServerError)?;
        if !local_ok {
            return Err(ServerError);
        }
        Ok(report)
    }
}
