//! Explicit current-machine journal metadata, never raw component output.
use clap::{Args, ValueEnum};
use dutkit_core::topology::ReviewablePlan;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeSet, future::Future, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const PIPE_LIMIT: u64 = 65_536;
const TIMEOUT: Duration = Duration::from_secs(2);
const ERROR: &str = "local component journal unavailable, unsafe, unsupported or invalid";

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Component {
    Gateway,
    Transport,
    Hardware,
}

#[derive(Args)]
pub struct LogsArgs {
    #[arg(long, value_enum)]
    pub component: Component,
    #[arg(long)]
    pub topology: PathBuf,
    #[arg(long)]
    pub host: String,
    #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u16).range(1..=200))]
    pub limit: u16,
}

struct Output {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}
trait JournalReader {
    fn read(&self, units: &[String], limit: u16) -> impl Future<Output = Result<Output, ()>>;
}
struct LocalJournal;
impl JournalReader for LocalJournal {
    async fn read(&self, units: &[String], limit: u16) -> Result<Output, ()> {
        capture(journal_command(units, limit), TIMEOUT).await
    }
}

fn journal_command(units: &[String], limit: u16) -> Command {
    let mut command = Command::new("/usr/bin/journalctl");
    command
        .args(["--no-pager", "--output=json", "--quiet"])
        .arg(format!("--lines={limit}"));
    for unit in units {
        command.arg(format!("--unit={unit}"));
    }
    configure(&mut command);
    command
}

fn configure(command: &mut Command) {
    command
        .env_clear()
        .envs([("PATH", "/usr/bin:/bin"), ("LANG", "C"), ("LC_ALL", "C")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
}

async fn bounded_read(reader: impl AsyncRead + Unpin) -> Result<Vec<u8>, ()> {
    let mut bytes = Vec::new();
    reader
        .take(PIPE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ())?;
    if bytes.len() as u64 > PIPE_LIMIT {
        return Err(());
    }
    Ok(bytes)
}

async fn capture(mut command: Command, timeout: Duration) -> Result<Output, ()> {
    let budget = timeout.min(TIMEOUT);
    let deadline = tokio::time::Instant::now() + budget;
    let reap_budget = Duration::from_millis(100).min(budget / 2);
    let mut child = command.spawn().map_err(|_| ())?;
    let stdout = child.stdout.take().ok_or(())?;
    let stderr = child.stderr.take().ok_or(())?;
    let result = tokio::time::timeout_at(deadline - reap_budget, async {
        let (stdout, stderr, status) =
            tokio::try_join!(bounded_read(stdout), bounded_read(stderr), async {
                child.wait().await.map_err(|_| ())
            })?;
        Ok::<_, ()>(Output {
            code: status.code(),
            stdout,
            stderr,
        })
    })
    .await;
    match result {
        Ok(Ok(output)) => Ok(output),
        _ => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout_at(deadline, child.wait()).await;
            Err(())
        }
    }
}

fn safe_unit(unit: &str) -> bool {
    unit.len() <= 240
        && unit.starts_with("dutkit-")
        && unit.strip_suffix(".service").is_some_and(|stem| {
            stem.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

fn plan_units(plan: &ReviewablePlan) -> Result<Vec<String>, ()> {
    let mut units = BTreeSet::new();
    for file in &plan.files {
        if let Some(unit) = file.path.strip_prefix("systemd/") {
            if !safe_unit(unit) || !units.insert(unit.to_owned()) || units.len() > 32 {
                return Err(());
            }
        }
    }
    Ok(units.into_iter().collect())
}

// No Debug/Serialize on untrusted records. Derive rejects duplicate known fields;
// unknown fields are ignored, never retained in the output DTO.
#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Field {
    Text(String),
    Other(serde_json::Value),
    #[default]
    Missing,
}
impl Field {
    fn scalar(&self) -> Result<Option<&str>, ()> {
        match self {
            Self::Text(text) => Ok(Some(text)),
            Self::Missing => Ok(None),
            Self::Other(_) => Err(()),
        }
    }
}

#[derive(Deserialize)]
struct Record {
    #[serde(rename = "_SYSTEMD_UNIT", default)]
    source: Field,
    #[serde(rename = "UNIT", default)]
    target: Field,
    #[serde(rename = "_PID", default)]
    pid: Field,
    #[serde(rename = "_UID", default)]
    uid: Field,
    #[serde(rename = "__REALTIME_TIMESTAMP")]
    time: String,
    #[serde(rename = "PRIORITY", default)]
    priority: Field,
    #[serde(rename = "MESSAGE_ID", default)]
    message_id: Field,
    #[serde(rename = "MESSAGE", default)]
    message: Field,
}

#[derive(Serialize)]
struct Entry {
    unit: String,
    realtime_us: u64,
    priority: Option<u8>,
    event: &'static str,
}

fn classify(record: &Record, manager: bool) -> &'static str {
    // Binary, oversized or non-scalar messages never influence classification.
    match &record.message {
        Field::Text(message) if message.len() <= 4096 => {}
        Field::Missing => {}
        Field::Other(value) => {
            let _ = value;
            return "message_suppressed";
        }
        _ => return "message_suppressed",
    }
    if !manager {
        return "message_suppressed";
    }
    // Identifier values verified against systemd v257 sd-messages.h; data only.
    match record.message_id.scalar().ok().flatten() {
        Some("7d4958e842da4a758f6c1cdc7b36dcc5") => "unit_starting",
        Some("39f53479d3a045ac8e11786248231fbf") => "unit_started",
        Some("de5b426a63be47a7b6ac3eaac82e2f6f") => "unit_stopping",
        Some("9d1aaa27d60140bd96365438aad20286") => "unit_stopped",
        Some("be02cf6855d2428ba40df7e9d022f03d" | "d9b373ed55a64feb8242e02dbe79a49c") => {
            "unit_failed"
        }
        _ => "message_suppressed",
    }
}

fn parse_entries(bytes: &[u8], units: &[String], limit: u16) -> Result<Vec<Entry>, ()> {
    if bytes.len() as u64 > PIPE_LIMIT {
        return Err(());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut entries = Vec::new();
    for line in text.lines() {
        if entries.len() >= usize::from(limit) || line.is_empty() {
            return Err(());
        }
        let record: Record = serde_json::from_str(line).map_err(|_| ())?;
        let source = record.source.scalar()?;
        let target = record.target.scalar()?;
        let pid = record.pid.scalar()?;
        let uid = record.uid.scalar()?;
        record.message_id.scalar()?;
        if let Field::Other(value) = &record.message {
            if !value.as_array().is_some_and(|bytes| {
                bytes
                    .iter()
                    .all(|byte| byte.as_u64().is_some_and(|n| n <= 255))
            }) {
                return Err(());
            }
        }
        let manager = pid == Some("1") && uid == Some("0");
        let selected = |name: &str| units.iter().any(|unit| unit == name);
        let unit = if manager && target.is_some_and(selected) {
            // PID1 normally belongs to init.scope. A second selected-unit claim
            // must agree with the manager's target, not override it.
            if source.is_some_and(|name| selected(name) && Some(name) != target) {
                return Err(());
            }
            target.ok_or(())?
        } else if let Some(source) = source.filter(|name| selected(name)) {
            if target.is_some_and(|name| name != source) {
                return Err(());
            }
            source
        } else {
            return Err(());
        };
        let realtime_us = record.time.parse::<u64>().map_err(|_| ())?;
        if realtime_us == 0 || realtime_us.to_string() != record.time {
            return Err(());
        }
        let priority = match record.priority.scalar()? {
            None => None,
            Some(value) if value.len() == 1 && matches!(value.as_bytes()[0], b'0'..=b'7') => {
                Some(value.as_bytes()[0] - b'0')
            }
            _ => return Err(()),
        };
        entries.push(Entry {
            unit: unit.to_owned(),
            realtime_us,
            priority,
            event: classify(&record, manager),
        });
    }
    Ok(entries)
}

async fn collect(
    plan: &ReviewablePlan,
    limit: u16,
    reader: &impl JournalReader,
) -> Result<serde_json::Value, ()> {
    if !(1..=200).contains(&limit) {
        return Err(());
    }
    let units = plan_units(plan)?;
    let (entries, diagnostics_suppressed) = if units.is_empty() {
        (vec![], false)
    } else {
        let output = reader.read(&units, limit).await?;
        if output.code != Some(0) || output.stderr.len() as u64 > PIPE_LIMIT {
            return Err(());
        }
        (
            parse_entries(&output.stdout, &units, limit)?,
            !output.stderr.is_empty(),
        )
    };
    Ok(
        json!({"scope": "local_transport_journal_metadata", "component": "transport",
        "local_machine_only": true, "remote_host_verified": false, "installed_ownership_verified": false,
        "os_journal_permissions_used": true, "raw_messages_included": false, "services_changed": false,
        "untrusted": true, "no_transport_units": units.is_empty(), "units": units, "limit": limit,
        "entries": entries, "visible_entries_only": true, "history_complete": false,
        "diagnostics_suppressed": diagnostics_suppressed}),
    )
}

pub async fn run(args: &LogsArgs, output_json: bool) -> u8 {
    let result = if args.component != Component::Transport {
        Err(())
    } else {
        match crate::lifecycle_cli::load_plan(&args.topology, &args.host) {
            Ok(plan) => collect(&plan, args.limit, &LocalJournal).await,
            Err(_) => Err(()),
        }
    };
    let value = match result {
        Ok(data) => json!({"ok": true, "data": data}),
        Err(()) => {
            if !output_json {
                eprintln!("dutkit: {ERROR}");
                return 2;
            }
            json!({"ok": false, "error": {"code": "INVALID_ARGUMENT", "message": ERROR, "retryable": false}})
        }
    };
    use std::io::Write;
    let code = if value["ok"] == true { 0 } else { 2 };
    let text = if output_json {
        serde_json::to_string(&value)
    } else {
        serde_json::to_string_pretty(&value)
    };
    match text {
        Ok(text) if writeln!(std::io::stdout().lock(), "{text}").is_ok() => code,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const UNIT: &str = "dutkit-agent-api.service";
    fn units() -> Vec<String> {
        vec![UNIT.into()]
    }
    fn record() -> serde_json::Value {
        json!({"_SYSTEMD_UNIT": UNIT, "__REALTIME_TIMESTAMP": "123456", "PRIORITY": "6",
            "MESSAGE": "Bearer PRIVATE_UART /private/key ssh evil\u{001b}[31m", "_HOSTNAME": "PRIVATE_HOST"})
    }
    fn parse(value: &serde_json::Value) -> Result<Vec<Entry>, ()> {
        parse_entries(&serde_json::to_vec(value).unwrap(), &units(), 50)
    }
    fn plan() -> ReviewablePlan {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("topology.toml");
        crate::lifecycle_cli::create_draft(&file).unwrap();
        crate::lifecycle_cli::load_plan(&file, "compute").unwrap()
    }

    #[test]
    fn exact_arguments_environment_and_no_arbitrary_executor() {
        let cmd = journal_command(&units(), 50);
        assert_eq!(cmd.as_std().get_program(), "/usr/bin/journalctl");
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            vec![
                "--no-pager",
                "--output=json",
                "--quiet",
                "--lines=50",
                "--unit=dutkit-agent-api.service"
            ]
        );
        let env: Vec<_> = cmd
            .as_std()
            .get_envs()
            .map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap()))
            .collect();
        assert_eq!(
            env,
            vec![("LANG", "C"), ("LC_ALL", "C"), ("PATH", "/usr/bin:/bin")]
        );
    }

    #[test]
    fn units_are_exact_generated_paths_unique_bounded_and_safe() {
        let mut plan = plan();
        assert!(!plan_units(&plan).unwrap().is_empty());
        let original = plan.files.clone();
        for bad in [
            "other.service",
            "dutkit-../escape.service",
            "dutkit-evil;cmd.service",
            "dutkit-é.service",
            "dutkit-*.service",
        ] {
            plan.files = original.clone();
            plan.files.push(dutkit_core::topology::PlannedFile {
                path: format!("systemd/{bad}"),
                contents: String::new(),
            });
            assert!(plan_units(&plan).is_err());
        }
        plan.files = original.clone();
        let duplicate = plan
            .files
            .iter()
            .find(|f| f.path.starts_with("systemd/"))
            .unwrap()
            .clone();
        plan.files.push(duplicate);
        assert!(plan_units(&plan).is_err());
        plan.files.clear();
        for n in 0..33 {
            plan.files.push(dutkit_core::topology::PlannedFile {
                path: format!("systemd/dutkit-{n}.service"),
                contents: String::new(),
            });
        }
        assert!(plan_units(&plan).is_err());
        assert!(!safe_unit(&format!("dutkit-{}.service", "a".repeat(240))));
    }

    #[test]
    fn metadata_projection_suppresses_every_raw_field_and_binary_messages() {
        let entry = parse(&record()).unwrap();
        let value = serde_json::to_value(entry).unwrap();
        assert_eq!(
            value[0],
            json!({"unit": UNIT, "realtime_us": 123456, "priority": 6, "event": "message_suppressed"})
        );
        assert!(!value.to_string().contains("PRIVATE"));
        let mut binary = record();
        binary["MESSAGE"] = json!([27, 255, 0, 65]);
        assert_eq!(parse(&binary).unwrap()[0].event, "message_suppressed");
        binary["MESSAGE"] = json!("x".repeat(4097));
        assert_eq!(parse(&binary).unwrap()[0].event, "message_suppressed");
        binary.as_object_mut().unwrap().remove("PRIORITY");
        assert_eq!(parse(&binary).unwrap()[0].priority, None);
    }

    #[test]
    fn manager_provenance_and_known_ids_only_not_message_substrings() {
        for (id, event) in [
            ("7d4958e842da4a758f6c1cdc7b36dcc5", "unit_starting"),
            ("39f53479d3a045ac8e11786248231fbf", "unit_started"),
            ("de5b426a63be47a7b6ac3eaac82e2f6f", "unit_stopping"),
            ("9d1aaa27d60140bd96365438aad20286", "unit_stopped"),
            ("be02cf6855d2428ba40df7e9d022f03d", "unit_failed"),
            ("d9b373ed55a64feb8242e02dbe79a49c", "unit_failed"),
        ] {
            let mut value = record();
            value["MESSAGE_ID"] = json!(id);
            assert_eq!(parse(&value).unwrap()[0].event, "message_suppressed");
            value["_SYSTEMD_UNIT"] = json!("init.scope");
            value["UNIT"] = json!(UNIT);
            value["_PID"] = json!("1");
            value["_UID"] = json!("0");
            assert_eq!(parse(&value).unwrap()[0].event, event);
            value["_PID"] = json!("2");
            assert!(parse(&value).is_err());
        }
    }

    #[test]
    fn malformed_ambiguous_and_out_of_scope_records_fail_closed() {
        for (key, bad) in [
            ("_SYSTEMD_UNIT", json!("foreign.service")),
            ("_SYSTEMD_UNIT", json!([UNIT])),
            ("UNIT", json!("foreign.service")),
            ("_PID", json!(1)),
            ("_UID", json!(["0"])),
            ("MESSAGE_ID", json!(["id"])),
            ("MESSAGE", json!({"bad": 1})),
            ("MESSAGE", json!([256])),
            ("PRIORITY", json!("8")),
            ("PRIORITY", json!(null)),
            ("PRIORITY", json!("01")),
            ("__REALTIME_TIMESTAMP", json!("0")),
            ("__REALTIME_TIMESTAMP", json!("0123")),
            ("__REALTIME_TIMESTAMP", json!("+123")),
            ("__REALTIME_TIMESTAMP", json!("18446744073709551616")),
            ("__REALTIME_TIMESTAMP", json!(123)),
        ] {
            let mut value = record();
            value[key] = bad;
            assert!(parse(&value).is_err(), "field {key}");
        }
        let valid = serde_json::to_string(&record()).unwrap();
        for key in [
            "_SYSTEMD_UNIT",
            "UNIT",
            "_PID",
            "_UID",
            "MESSAGE",
            "MESSAGE_ID",
            "PRIORITY",
            "__REALTIME_TIMESTAMP",
        ] {
            let duplicate = format!("{{\"{key}\":\"x\",\"{key}\":\"x\",{}", &valid[1..]);
            assert!(parse_entries(duplicate.as_bytes(), &units(), 50).is_err());
        }
        assert!(parse_entries(b"{PRIVATE", &units(), 50).is_err());
        assert!(parse_entries(&[255], &units(), 50).is_err());
        assert!(parse_entries(format!("{valid}\n{valid}\n").as_bytes(), &units(), 1).is_err());
        assert!(parse_entries(&vec![b' '; 65537], &units(), 50).is_err());
        let mut conflicting = record();
        conflicting["UNIT"] = json!("dutkit-other.service");
        conflicting["_PID"] = json!("1");
        conflicting["_UID"] = json!("0");
        let selected = vec![UNIT.into(), "dutkit-other.service".into()];
        assert!(parse_entries(&serde_json::to_vec(&conflicting).unwrap(), &selected, 50).is_err());
    }

    struct Fake {
        calls: Cell<usize>,
        output: Output,
    }
    impl JournalReader for Fake {
        async fn read(&self, _: &[String], _: u16) -> Result<Output, ()> {
            self.calls.set(self.calls.get() + 1);
            Ok(Output {
                code: self.output.code,
                stdout: self.output.stdout.clone(),
                stderr: self.output.stderr.clone(),
            })
        }
    }
    fn fake(code: i32, stdout: &[u8], stderr: &[u8]) -> Fake {
        Fake {
            calls: Cell::new(0),
            output: Output {
                code: Some(code),
                stdout: stdout.into(),
                stderr: stderr.into(),
            },
        }
    }

    #[tokio::test]
    async fn empty_plan_skips_subprocess_and_empty_journal_is_not_health() {
        let reader = fake(0, b"", b"PRIVATE permission warning");
        let mut plan = plan();
        let data = collect(&plan, 50, &reader).await.unwrap();
        assert_eq!(data["history_complete"], false);
        assert_eq!(data["visible_entries_only"], true);
        assert_eq!(data["diagnostics_suppressed"], true);
        assert_eq!(data["remote_host_verified"], false);
        assert!(!data.to_string().contains("PRIVATE"));
        plan.files.clear();
        let data = collect(&plan, 50, &reader).await.unwrap();
        assert_eq!(data["no_transport_units"], true);
        assert_eq!(reader.calls.get(), 1);
        assert!(collect(&plan, 0, &reader).await.is_err());
    }

    #[tokio::test]
    async fn no_partial_success_for_bad_status_or_malformed_stdout() {
        for reader in [
            fake(1, b"", b"PRIVATE"),
            fake(0, b"PRIVATE invalid JSON", b""),
        ] {
            assert!(collect(&plan(), 50, &reader).await.is_err());
        }
    }

    // Only owned fixtures exercise process capture; never journalctl/systemctl.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn owned_fixture_process_timeout_both_pipe_overflows_and_environment() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture.py");
        std::fs::write(&path, "import os,sys,time\nmode=sys.argv[1]\nif mode=='sleep': time.sleep(10)\nif mode=='out': os.write(1,b'x'*100000);time.sleep(10)\nif mode=='err': os.write(2,b'x'*100000);time.sleep(10)\nif mode=='fail': sys.exit(7)\nif mode=='env': print(','.join(sorted(os.environ)))\n").unwrap();
        for mode in ["sleep", "out", "err", "fail", "env"] {
            let mut cmd = Command::new("/usr/bin/python3");
            cmd.arg(&path).arg(mode);
            configure(&mut cmd);
            let start = tokio::time::Instant::now();
            let result = capture(cmd, Duration::from_millis(100)).await;
            assert!(start.elapsed() < TIMEOUT);
            match mode {
                "fail" => assert_eq!(result.unwrap().code, Some(7)),
                "env" => assert_eq!(result.unwrap().stdout, b"LANG,LC_ALL,PATH\n"),
                _ => assert!(result.is_err()),
            }
        }
        assert_eq!(
            bounded_read(&vec![0; 65536][..]).await.unwrap().len(),
            65536
        );
        assert!(bounded_read(&vec![0; 65537][..]).await.is_err());
    }
}
