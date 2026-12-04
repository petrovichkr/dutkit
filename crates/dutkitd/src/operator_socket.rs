//! Local-only Unix peer authentication and single-use exact-plan reconciliation.
//! No HTTP/MCP endpoint or deserialized principal can enter this boundary.
use crate::{
    operator_policy::{OperatorPolicy, OperatorPolicyError},
    runtime_dir::RuntimeDir,
    worker::{MockControl, WorkerError},
};
use dutkit_core::storage::{
    JournalContext, JournalError, ReconciliationPlan, StandReconciliationPlan,
};
use dutkit_protocol::{ErrorCode, Id};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fmt, fs,
    future::Future,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Mutex, Semaphore},
    task::JoinSet,
};

const MAX_FRAME: usize = 4096;
// Full member/group lists for up to 4096 fixtures and 128-byte IDs.
const MAX_STAND_PLAN_FRAME: usize = 2 * 1024 * 1024;
const PLAN_TTL: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct OperatorSocketError;
impl fmt::Display for OperatorSocketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("private local operator socket unavailable")
    }
}
impl std::error::Error for OperatorSocketError {}

/// Reload requests are serialized separately; no policy lock is held across an
/// await. Final application reacquires authorization inside the worker turn.
pub(crate) struct PolicySource {
    path: PathBuf,
    policy: OperatorPolicy,
    reload: std::sync::Mutex<()>,
}
impl PolicySource {
    fn authorize<T>(&self, uid: u32, operation: impl FnOnce() -> T) -> Result<T, ErrorCode> {
        let _reload = self.reload.lock().map_err(|_| ErrorCode::OutcomeUnknown)?;
        self.policy.reload(&self.path).map_err(policy_error)?;
        let verifier = self.policy.verifier();
        let grant = verifier.authorize(uid).map_err(policy_error)?;
        verifier
            .with_authorized(&grant, operation)
            .map_err(policy_error)
    }
}
fn policy_error(error: OperatorPolicyError) -> ErrorCode {
    match error {
        OperatorPolicyError::Denied => ErrorCode::Forbidden,
        _ => ErrorCode::OutcomeUnknown,
    }
}

/// Constructed only from an authenticated Unix connection and its stored plan.
/// The request includes no asserted user, role, plan body or stop evidence.
pub(crate) struct OperatorApply {
    source: Arc<PolicySource>,
    uid: u32,
    deadline: Instant,
    plan: OperatorPlan,
    context: JournalContext,
}
impl OperatorApply {
    pub(crate) fn apply(
        self,
        operation: impl FnOnce(OperatorPlan, JournalContext) -> Result<(), WorkerError>,
    ) -> Result<(), WorkerError> {
        let Self {
            source,
            uid,
            deadline,
            plan,
            context,
        } = self;
        source
            .authorize(uid, || {
                if Instant::now() >= deadline {
                    return Err(WorkerError::Core(JournalError::Domain(
                        ErrorCode::ApprovalRequired,
                    )));
                }
                operation(plan, context)
            })
            .map_err(|code| WorkerError::Core(JournalError::Domain(code)))?
    }
}

struct SocketFile {
    _directory: RuntimeDir,
    path: PathBuf,
    dev: u64,
    inode: u64,
}
impl Drop for SocketFile {
    fn drop(&mut self) {
        // No unlink of a replaced foreign path; same-UID processes are trusted,
        // as for the runtime directory. The descriptor anchors renamed parents.
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.dev() == self.dev && m.ino() == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub struct OperatorSocket {
    listener: UnixListener,
    file: SocketFile,
    source: Arc<PolicySource>,
    control: MockControl,
}
impl OperatorSocket {
    pub async fn bind(
        runtime_dir: &Path,
        policy_path: &Path,
        control: MockControl,
    ) -> Result<Self, OperatorSocketError> {
        let directory = RuntimeDir::open_existing(runtime_dir).map_err(|_| OperatorSocketError)?;
        let source = Arc::new(PolicySource {
            path: policy_path.to_owned(),
            policy: OperatorPolicy::new(),
            reload: std::sync::Mutex::new(()),
        });
        let check = source.clone();
        tokio::task::spawn_blocking(move || check.policy.reload(&check.path))
            .await
            .map_err(|_| OperatorSocketError)?
            .map_err(|_| OperatorSocketError)?;
        let path = directory.operator_path();
        // bind refuses existing sockets, regular files and symlinks. Never
        // automatically remove a stale socket from a previous process.
        let listener =
            std::os::unix::net::UnixListener::bind(&path).map_err(|_| OperatorSocketError)?;
        let metadata = fs::symlink_metadata(&path).map_err(|_| OperatorSocketError)?;
        let file = SocketFile {
            _directory: directory,
            path,
            dev: metadata.dev(),
            inode: metadata.ino(),
        };
        fs::set_permissions(&file.path, fs::Permissions::from_mode(0o600))
            .map_err(|_| OperatorSocketError)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| OperatorSocketError)?;
        let listener = UnixListener::from_std(listener).map_err(|_| OperatorSocketError)?;
        Ok(Self {
            listener,
            file,
            source,
            control,
        })
    }

    pub async fn run(
        self,
        shutdown: impl Future<Output = ()> + Send,
    ) -> Result<(), OperatorSocketError> {
        let Self {
            listener,
            file,
            source,
            control,
        } = self;
        let limit = Arc::new(Semaphore::new(16));
        let mut tasks = JoinSet::new();
        tokio::pin!(shutdown);
        let result = loop {
            tokio::select! {
                _ = &mut shutdown => break Ok(()),
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
                accepted = listener.accept() => {
                    let (stream, _) = match accepted { Ok(pair) => pair, Err(_) => break Err(OperatorSocketError) };
                    let Ok(permit) = limit.clone().try_acquire_owned() else { drop(stream); continue; };
                    let Ok(peer) = stream.peer_cred() else { drop(stream); continue; };
                    let source = source.clone(); let control = control.clone();
                    tasks.spawn(async move {
                        let _permit = permit;
                        connection(stream, peer.uid(), source, control).await;
                    });
                }
            }
        };
        drop(listener);
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        drop(file);
        result
    }
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Prepare { group_id: Id },
    PrepareStand { stand_id: Id },
    Confirm { plan_id: Id, confirmation: String },
    Reject { plan_id: Id },
}

pub(crate) enum OperatorPlan {
    Group(ReconciliationPlan),
    Stand(StandReconciliationPlan),
}

impl OperatorPlan {
    fn confirmation(&self) -> String {
        match self {
            Self::Group(plan) => format!(
                "reconcile {} revision {}",
                plan.block().group_id.as_str(),
                plan.block().revision
            ),
            Self::Stand(plan) => format!(
                "reconcile stand {} epoch {} revision {}",
                plan.stand_id().as_str(),
                plan.epoch(),
                plan.revision()
            ),
        }
    }

    fn applied(&self) -> Value {
        match self {
            Self::Group(plan) => {
                json!({"group_id":plan.block().group_id,"revision":plan.block().revision})
            }
            Self::Stand(plan) => {
                json!({"stand_id":plan.stand_id(),"lease_id":plan.lease_id(),
                    "epoch":plan.epoch(),"revision":plan.revision()})
            }
        }
    }
}

struct Pending {
    id: Id,
    plan: OperatorPlan,
    confirmation: String,
    deadline: Instant,
}

async fn frame(stream: &mut UnixStream) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        let byte = stream.read_u8().await.ok()?;
        if byte == b'\n' {
            return Some(bytes);
        }
        if bytes.len() == MAX_FRAME {
            return None;
        }
        bytes.push(byte);
    }
}
async fn connection(
    mut stream: UnixStream,
    uid: u32,
    source: Arc<PolicySource>,
    control: MockControl,
) {
    let pending = Mutex::new(None);
    for _ in 0..128 {
        let Ok(Some(bytes)) =
            tokio::time::timeout(Duration::from_secs(120), frame(&mut stream)).await
        else {
            break;
        };
        let checked = source.clone();
        let authorized = tokio::task::spawn_blocking(move || checked.authorize(uid, || ())).await;
        let response = match authorized {
            Ok(Ok(())) => match serde_json::from_slice::<Request>(&bytes) {
                Ok(request) => handle(request, uid, &source, &control, &pending).await,
                Err(_) => failure(ErrorCode::InvalidArgument),
            },
            _ => {
                *pending.lock().await = None;
                failure(ErrorCode::Forbidden)
            }
        };
        let Ok(mut response) = serde_json::to_vec(&response) else {
            break;
        };
        // Request frames remain small. Only prepare_stand can return a full
        // catalog-derived membership list.
        if response.len() > MAX_STAND_PLAN_FRAME {
            *pending.lock().await = None;
            response = failure(ErrorCode::OutcomeUnknown).to_string().into_bytes();
        }
        response.extend_from_slice(b"\n");
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), stream.write_all(&response)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}
fn failure(code: ErrorCode) -> Value {
    json!({"ok":false,"error":{"code":code,"message":code.to_string(),"retryable":false}})
}
fn worker_error(error: WorkerError) -> Value {
    failure(match error {
        WorkerError::Core(JournalError::Domain(code)) | WorkerError::ReadFailed { code, .. } => {
            code
        }
        _ => ErrorCode::OutcomeUnknown,
    })
}
fn plan_id() -> Result<Id, ErrorCode> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| ErrorCode::OutcomeUnknown)?;
    Id::try_from(format!(
        "approval-{}",
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}
async fn prepare(
    pending: &Mutex<Option<Pending>>,
    plan: impl Future<Output = Result<OperatorPlan, WorkerError>>,
) -> Value {
    *pending.lock().await = None;
    let plan = match plan.await {
        Ok(plan) => plan,
        Err(error) => return worker_error(error),
    };
    let id = match plan_id() {
        Ok(id) => id,
        Err(code) => return failure(code),
    };
    let confirmation = plan.confirmation();
    let mut data = plan
        .applied()
        .as_object()
        .cloned()
        .expect("applied metadata is a JSON object");
    data.extend([
        ("plan_id".into(), json!(id)),
        ("confirmation".into(), json!(confirmation)),
        ("expires_in_seconds".into(), json!(PLAN_TTL.as_secs())),
        ("backend".into(), json!("mock")),
    ]);
    match &plan {
        OperatorPlan::Group(group) => data.extend([
            ("epoch".into(), json!(group.epoch())),
            ("job_id".into(), json!(group.block().job_id)),
        ]),
        OperatorPlan::Stand(stand) => data.extend([
            ("members".into(), json!(stand.members().collect::<Vec<_>>())),
            (
                "blocked_groups".into(),
                json!(stand.blocked_groups().collect::<Vec<_>>()),
            ),
        ]),
    }
    *pending.lock().await = Some(Pending {
        id,
        plan,
        confirmation,
        deadline: Instant::now() + PLAN_TTL,
    });
    json!({"ok":true,"data":data})
}

async fn handle(
    request: Request,
    uid: u32,
    source: &Arc<PolicySource>,
    control: &MockControl,
    pending: &Mutex<Option<Pending>>,
) -> Value {
    match request {
        Request::Prepare { group_id } => {
            prepare(pending, async {
                control
                    .prepare_reconciliation(group_id)
                    .await
                    .map(OperatorPlan::Group)
            })
            .await
        }
        Request::PrepareStand { stand_id } => {
            prepare(pending, async {
                control
                    .prepare_stand_reconciliation(stand_id)
                    .await
                    .map(OperatorPlan::Stand)
            })
            .await
        }
        Request::Reject { plan_id } => match pending.lock().await.take() {
            Some(plan) if plan.id == plan_id => json!({"ok":true,"data":{}}),
            _ => failure(ErrorCode::ApprovalRequired),
        },
        Request::Confirm {
            plan_id,
            confirmation,
        } => {
            let Some(plan) = pending.lock().await.take() else {
                return failure(ErrorCode::ApprovalRequired);
            };
            if plan.id != plan_id || plan.confirmation != confirmation {
                return failure(ErrorCode::InvalidArgument);
            }
            if Instant::now() >= plan.deadline {
                return failure(ErrorCode::ApprovalRequired);
            }
            let context = JournalContext::new(
                Id::try_from(format!("unix-uid-{uid}")).expect("u32 UID fits"),
                plan.id,
            );
            let applied = plan.plan.applied();
            let request = OperatorApply {
                source: source.clone(),
                uid,
                deadline: plan.deadline,
                plan: plan.plan,
                context,
            };
            // Losing this response never requeues the plan or repeats application.
            match tokio::time::timeout(
                Duration::from_secs(10),
                control.confirm_operator_reconciliation(request),
            )
            .await
            {
                Ok(Ok(())) => {
                    json!({"ok":true,"data":applied})
                }
                Ok(Err(error)) => worker_error(error),
                Err(_) => failure(ErrorCode::OutcomeUnknown),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_authorization_reloads_even_after_successful_admission_and_holds_policy_read_lock() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("operators.json");
        let uid = rustix::process::geteuid().as_raw();
        fs::write(
            &path,
            serde_json::to_vec(&json!({"schema_version":1,"operator_uids":[uid]})).unwrap(),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let source = PolicySource {
            path: path.clone(),
            policy: OperatorPolicy::new(),
            reload: std::sync::Mutex::new(()),
        };
        source.authorize(uid, || ()).unwrap();
        // A request admitted before an administrator's file update must be
        // rejected when it finally reaches the serialized worker callback.
        fs::write(&path, b"{\"schema_version\":1,\"operator_uids\":[]}").unwrap();
        let called = std::cell::Cell::new(false);
        assert_eq!(
            source.authorize(uid, || called.set(true)),
            Err(ErrorCode::Forbidden)
        );
        assert!(!called.get());
        fs::write(&path, b"invalid secret payload").unwrap();
        assert_eq!(
            source.authorize(uid, || called.set(true)),
            Err(ErrorCode::OutcomeUnknown)
        );
        assert!(!called.get());
    }
}
