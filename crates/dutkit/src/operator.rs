//! Interactive local recovery only; no bearer, HTTP or asserted UID is sent.
use clap::Subcommand;
use dutkit_protocol::{ErrorCode, Id};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

const MAX_FRAME: usize = 4096;
const MAX_STAND_PLAN_FRAME: usize = 2 * 1024 * 1024;

#[derive(Subcommand)]
pub enum Command {
    /// Display a private mock recovery plan and require exact interactive confirmation.
    Reconcile {
        #[arg(required_unless_present = "stand", conflicts_with = "stand")]
        group_id: Option<String>,
        /// Reconcile an uncertain v2 stand lease across all of its members.
        #[arg(long, value_name = "STAND_ID")]
        stand: Option<String>,
        /// Explicit local private runtime/operator.sock; never an HTTP endpoint.
        #[arg(long)]
        socket: PathBuf,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupPlan {
    plan_id: Id,
    group_id: Id,
    revision: u64,
    epoch: u64,
    #[serde(rename = "job_id")]
    _job_id: Id,
    confirmation: String,
    expires_in_seconds: u64,
    backend: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StandPlan {
    plan_id: Id,
    stand_id: Id,
    lease_id: Id,
    revision: u64,
    epoch: u64,
    members: Vec<Id>,
    blocked_groups: Vec<Id>,
    confirmation: String,
    expires_in_seconds: u64,
    backend: String,
}

fn checked_socket(path: &Path) -> Result<u32, ErrorCode> {
    let uid = std::fs::metadata("/proc/self")
        .map_err(|_| ErrorCode::Forbidden)?
        .uid();
    let normalized: PathBuf = path.components().collect();
    if normalized != path
        || !path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(ErrorCode::InvalidArgument);
    }
    let parent = path.parent().ok_or(ErrorCode::InvalidArgument)?;
    for ancestor in parent.ancestors() {
        let metadata = std::fs::symlink_metadata(ancestor).map_err(|_| ErrorCode::Forbidden)?;
        if !metadata.is_dir()
            || (metadata.uid() != 0 && metadata.uid() != uid)
            || (metadata.mode() & 0o022 != 0
                && !(metadata.uid() == 0 && metadata.mode() & 0o1000 != 0))
        {
            return Err(ErrorCode::Forbidden);
        }
    }
    let parent = std::fs::symlink_metadata(parent).map_err(|_| ErrorCode::Forbidden)?;
    let socket = std::fs::symlink_metadata(path).map_err(|_| ErrorCode::NotFound)?;
    if parent.uid() != uid
        || parent.mode() & 0o7777 != 0o700
        || socket.uid() != uid
        || socket.mode() & 0o7777 != 0o600
        || !socket.file_type().is_socket()
        || socket.nlink() != 1
    {
        return Err(ErrorCode::Forbidden);
    }
    Ok(uid)
}

async fn exchange(
    stream: &mut BufReader<UnixStream>,
    request: Value,
    mutating: bool,
    max_frame: usize,
) -> Result<Value, ErrorCode> {
    let read = async {
        let mut bytes = serde_json::to_vec(&request).map_err(|_| ErrorCode::InvalidArgument)?;
        bytes.extend_from_slice(b"\n");
        stream
            .get_mut()
            .write_all(&bytes)
            .await
            .map_err(|_| ErrorCode::OutcomeUnknown)?;
        let mut frame = Vec::new();
        loop {
            let byte = stream
                .read_u8()
                .await
                .map_err(|_| ErrorCode::OutcomeUnknown)?;
            if byte == b'\n' {
                break;
            }
            if frame.len() == max_frame {
                return Err(ErrorCode::OutcomeUnknown);
            }
            frame.push(byte);
        }
        let value: Value = serde_json::from_slice(&frame).map_err(|_| ErrorCode::OutcomeUnknown)?;
        let object = value.as_object().ok_or(ErrorCode::OutcomeUnknown)?;
        match value["ok"].as_bool() {
            Some(true) if object.len() == 2 && object.contains_key("data") => {
                Ok(value["data"].clone())
            }
            Some(false) if object.len() == 2 && object.contains_key("error") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Failure {
                    code: ErrorCode,
                    message: String,
                    retryable: bool,
                }
                let failure: Failure = serde_json::from_value(value["error"].clone())
                    .map_err(|_| ErrorCode::OutcomeUnknown)?;
                if failure.retryable || failure.message != failure.code.to_string() {
                    return Err(ErrorCode::OutcomeUnknown);
                }
                Err(failure.code)
            }
            _ => Err(ErrorCode::OutcomeUnknown),
        }
    };
    match tokio::time::timeout(Duration::from_secs(15), read).await {
        Ok(result) => result,
        Err(_) => Err(if mutating {
            ErrorCode::OutcomeUnknown
        } else {
            ErrorCode::Timeout
        }),
    }
}

pub async fn run(command: &Command, output_json: bool) -> u8 {
    // No --yes, pipe or redirected-input approval. This check occurs before even
    // opening a socket. Ordinary read-only/network commands remain noninteractive.
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        eprintln!(
            "dutkit: local operator recovery requires interactive confirmation on a terminal"
        );
        return 2;
    }
    let result = reconcile(command).await;
    match result {
        Ok(data) => {
            if output_json {
                println!("{}", json!({"ok":true,"data":data}));
            } else if data.get("stand_id").is_some() {
                println!(
                    "Mock stand lease retired; previous I/O outcomes and separate job blocks are unchanged."
                );
            } else {
                println!(
                    "Mock group recovery applied; previous operation outcome remains unknown."
                );
            }
            0
        }
        Err(code) => {
            if output_json {
                println!(
                    "{}",
                    json!({"ok":false,"error":{"code":code,"message":code.to_string(),"retryable":false}})
                );
            }
            eprintln!("dutkit: {code}");
            match code {
                ErrorCode::InvalidArgument => 2,
                ErrorCode::Unauthorized | ErrorCode::Forbidden => 3,
                ErrorCode::Busy | ErrorCode::LeaseExpired => 4,
                ErrorCode::Timeout | ErrorCode::DeviceOffline => 5,
                ErrorCode::NotFound => 6,
                ErrorCode::ApprovalRequired => 7,
                ErrorCode::OutcomeUnknown => 8,
                _ => 1,
            }
        }
    }
}

async fn reconcile(command: &Command) -> Result<Value, ErrorCode> {
    let Command::Reconcile {
        group_id,
        stand,
        socket,
    } = command;
    let (target, is_stand) = match (group_id, stand) {
        (Some(group), None) => (Id::try_from(group.clone())?, false),
        (None, Some(stand)) => (Id::try_from(stand.clone())?, true),
        _ => return Err(ErrorCode::InvalidArgument),
    };
    let expected_uid = checked_socket(socket)?;
    let stream = tokio::time::timeout(Duration::from_secs(5), UnixStream::connect(socket))
        .await
        .map_err(|_| ErrorCode::Timeout)?
        .map_err(|_| ErrorCode::NotFound)?;
    if stream.peer_cred().map_err(|_| ErrorCode::Forbidden)?.uid() != expected_uid {
        return Err(ErrorCode::Forbidden);
    }
    let mut stream = BufReader::new(stream);
    let prepare = if is_stand {
        json!({"command":"prepare_stand","stand_id":target})
    } else {
        json!({"command":"prepare","group_id":target})
    };
    let max_frame = if is_stand {
        MAX_STAND_PLAN_FRAME
    } else {
        MAX_FRAME
    };
    let data = exchange(&mut stream, prepare, false, max_frame).await?;
    let (plan_id, exact, expected_result) = if is_stand {
        let plan: StandPlan =
            serde_json::from_value(data.clone()).map_err(|_| ErrorCode::OutcomeUnknown)?;
        let exact = format!(
            "reconcile stand {} epoch {} revision {}",
            target.as_str(),
            plan.epoch,
            plan.revision
        );
        if plan.stand_id != target
            || plan.confirmation != exact
            || plan.backend != "mock"
            || plan.expires_in_seconds != 60
            || plan.epoch == 0
            || plan.revision == 0
            || plan.members.is_empty()
            || !plan.members.is_sorted_by(|a, b| a.as_str() < b.as_str())
            || !plan
                .blocked_groups
                .is_sorted_by(|a, b| a.as_str() < b.as_str())
        {
            return Err(ErrorCode::OutcomeUnknown);
        }
        (
            plan.plan_id,
            exact,
            json!({"stand_id":target,"lease_id":plan.lease_id,
            "epoch":plan.epoch,"revision":plan.revision}),
        )
    } else {
        let plan: GroupPlan =
            serde_json::from_value(data.clone()).map_err(|_| ErrorCode::OutcomeUnknown)?;
        let exact = format!("reconcile {} revision {}", target.as_str(), plan.revision);
        if plan.group_id != target
            || plan.confirmation != exact
            || plan.backend != "mock"
            || plan.expires_in_seconds != 60
            || plan.epoch == 0
        {
            return Err(ErrorCode::OutcomeUnknown);
        }
        (
            plan.plan_id,
            exact,
            json!({"group_id":target,"revision":plan.revision}),
        )
    };
    eprintln!("Mock recovery plan (does not establish the old operation's result):");
    eprintln!("{data}");
    eprint!("Type exactly `{exact}` to approve, or anything else to reject: ");
    io::stderr()
        .flush()
        .map_err(|_| ErrorCode::ApprovalRequired)?;
    let entered = tokio::task::spawn_blocking(|| {
        // Bound input even on a hostile terminal. No shell is ever invoked.
        use std::io::{BufRead, Read};
        let mut text = String::new();
        io::stdin()
            .lock()
            .take(513)
            .read_line(&mut text)
            .map(|_| text)
    })
    .await
    .map_err(|_| ErrorCode::ApprovalRequired)?
    .map_err(|_| ErrorCode::ApprovalRequired)?;
    if entered.trim_end_matches(['\r', '\n']) != exact || entered.len() > 512 {
        let _ = exchange(
            &mut stream,
            json!({"command":"reject","plan_id":plan_id}),
            false,
            MAX_FRAME,
        )
        .await;
        return Err(ErrorCode::ApprovalRequired);
    }
    let applied = exchange(
        &mut stream,
        json!({"command":"confirm","plan_id":plan_id,"confirmation":exact}),
        true,
        MAX_FRAME,
    )
    .await?;
    if applied != expected_result {
        return Err(ErrorCode::OutcomeUnknown);
    }
    Ok(applied)
}
