//! Trusted local mock-only daemon preparation. All paths are administrator input,
//! never request fields. No discovery, physical device, subprocess or OS service.
use crate::{
    auth_file::FileCredentialProvider,
    protected_file::read_private_file,
    runtime_dir::RuntimeDir,
    worker::{ClientFactory, MockDevice, MockWorker, WorkerError, WorkerReport},
};
use dutkit_core::{
    clock::{Clock, MonotonicClock},
    config::Config,
    resources::DeviceCatalog,
};
use dutkit_protocol::Id;
use serde::Deserialize;
use std::{fmt, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::net::TcpListener;

pub struct StartupPaths {
    pub config: PathBuf,
    pub runtime_dir: PathBuf,
    pub credentials: PathBuf,
    pub fixtures: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupError {
    Configuration,
    Fixtures,
    Credentials,
    Runtime,
    Bind,
    Worker,
    Internal,
}
impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Configuration => "invalid or unsafe gateway configuration",
            Self::Fixtures => "invalid or unsafe explicit mock fixtures",
            Self::Credentials => "credential authority could not be initialized securely",
            Self::Runtime => "private runtime directory or database is unsafe",
            Self::Bind => "loopback listener could not be bound",
            Self::Worker => "mock worker could not be initialized",
            Self::Internal => "gateway initialization failed",
        })
    }
}
impl std::error::Error for StartupError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureFile {
    schema_version: u32,
    devices: Vec<Fixture>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    device_id: Id,
    identity: String,
    bytes: Vec<u8>,
    #[serde(default)]
    test_profiles: Vec<Id>,
    #[serde(default)]
    debug_service: Option<crate::worker::MockDebugService>,
    #[serde(default)]
    log_source: Option<crate::worker::MockLogSource>,
}

struct Loaded {
    address: SocketAddr,
    stand_mode: bool,
    catalog: DeviceCatalog,
    devices: Vec<MockDevice>,
    runtime: Arc<RuntimeDir>,
    credentials: Arc<FileCredentialProvider>,
}

impl Loaded {
    fn read(paths: StartupPaths, port: Option<u16>) -> Result<Self, StartupError> {
        let bytes =
            read_private_file(&paths.config, 1_048_576).map_err(|_| StartupError::Configuration)?;
        let toml = std::str::from_utf8(&bytes).map_err(|_| StartupError::Configuration)?;
        let config = Config::parse(toml).map_err(|_| StartupError::Configuration)?;
        let address = SocketAddr::new(config.server().bind, port.unwrap_or(config.server().port));
        let catalog = DeviceCatalog::from_config(&config);
        let bytes =
            read_private_file(&paths.fixtures, 1_048_576).map_err(|_| StartupError::Fixtures)?;
        let fixtures: FixtureFile =
            serde_json::from_slice(&bytes).map_err(|_| StartupError::Fixtures)?;
        if fixtures.schema_version != 1 || fixtures.devices.len() > 4096 {
            return Err(StartupError::Fixtures);
        }
        let devices = fixtures
            .devices
            .into_iter()
            .map(|fixture| {
                MockDevice::new(fixture.device_id, fixture.identity, fixture.bytes)
                    .with_test_profiles(fixture.test_profiles)
                    .with_debug_service(fixture.debug_service)
                    .with_log_source(fixture.log_source)
            })
            .collect();
        let runtime = Arc::new(
            RuntimeDir::open_existing(&paths.runtime_dir).map_err(|_| StartupError::Runtime)?,
        );
        // Never repair existing runtime files or accept public/foreign DB files.
        let database = runtime.database_path();
        for path in [database.clone(), {
            let mut name = database.as_os_str().to_os_string();
            name.push(".dutkit-lock");
            PathBuf::from(name)
        }] {
            use std::os::unix::fs::MetadataExt;
            match std::fs::symlink_metadata(&path) {
                Ok(meta)
                    if !meta.is_file()
                        || meta.uid() != rustix::process::geteuid().as_raw()
                        || meta.mode() & 0o7777 != 0o600
                        || meta.nlink() != 1 =>
                {
                    return Err(StartupError::Runtime);
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(StartupError::Runtime),
            }
        }
        let credentials = Arc::new(
            FileCredentialProvider::load(paths.credentials)
                .map_err(|_| StartupError::Credentials)?,
        );
        Ok(Self {
            address,
            stand_mode: config.schema_version() == 2,
            catalog,
            devices,
            runtime,
            credentials,
        })
    }
}

// Core owns this clock until AFTER SQLite teardown. The anchor must not live
// merely in the async owner: dropping that owner requests nonblocking shutdown,
// while already admitted work may still need /proc/self/fd/N to settle safely.
struct RuntimeClock {
    clock: MonotonicClock,
    _anchor: Arc<RuntimeDir>,
}
impl Clock for RuntimeClock {
    fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }
}

pub struct PreparedGateway {
    pub(crate) listener: TcpListener,
    pub(crate) worker: MockWorker,
    pub(crate) credentials: Arc<FileCredentialProvider>,
    pub(crate) clock: MonotonicClock,
    pub(crate) stand_mode: bool,
}

impl PreparedGateway {
    pub async fn prepare(paths: &StartupPaths, port: Option<u16>) -> Result<Self, StartupError> {
        let paths = StartupPaths {
            config: paths.config.clone(),
            runtime_dir: paths.runtime_dir.clone(),
            credentials: paths.credentials.clone(),
            fixtures: paths.fixtures.clone(),
        };
        let loaded = tokio::task::spawn_blocking(move || Loaded::read(paths, port))
            .await
            .map_err(|_| StartupError::Internal)??;
        // Bind before SQLite starts/recovery: a port conflict must not alter DB.
        let listener = TcpListener::bind(loaded.address)
            .await
            .map_err(|_| StartupError::Bind)?;
        let clock = MonotonicClock::default();
        let guarded_clock = RuntimeClock {
            clock: clock.clone(),
            _anchor: loaded.runtime.clone(),
        };
        let worker = MockWorker::start_file_authenticated(
            loaded.runtime.database_path(),
            loaded.catalog,
            guarded_clock,
            loaded.devices,
            64,
            loaded.credentials.clone(),
        )
        .await
        .map_err(|_| StartupError::Worker)?;
        Ok(Self {
            listener,
            worker,
            credentials: loaded.credentials,
            clock,
            stand_mode: loaded.stand_mode,
        })
    }

    pub fn address(&self) -> Result<SocketAddr, StartupError> {
        self.listener.local_addr().map_err(|_| StartupError::Bind)
    }
    pub fn client_factory(&self) -> Result<ClientFactory, WorkerError> {
        self.worker.client_factory()
    }
    pub fn authenticator(&self) -> crate::auth::Authenticator {
        self.credentials.authenticator()
    }
    pub fn clock(&self) -> MonotonicClock {
        self.clock.clone()
    }
    pub async fn shutdown(self) -> Result<WorkerReport, WorkerError> {
        drop(self.listener);
        self.worker.shutdown().await
    }
}
