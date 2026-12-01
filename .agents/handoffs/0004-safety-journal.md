# First B1 slice: durable safety journal

Status: in progress
Date: 2026-12-01
Base commit: 3cb34d4

Historical handoff. On the next owner request this slice was committed locally
as 31e04a5. Continue from [handoff 0005](0005-group-leases.md); statements below
describe the prior session, not the current checkout.

## Scope and acceptance

Owner requested commit + continuation. Created local commit 3cb34d4 for the
verified explicit-groups/observations slice. No push or repository publication.
Owner then explicitly approved rusqlite bundled SQLite (start with pinned 0.37.0
and verify Rust 1.88), plus local-only fail-closed reconciliation: Unix socket,
peer credentials, specific group/block revision, confirmed mock safe stop,
explicit operator confirmation and audit. No remote force-unlock or TTL/ready unlock.
First B1 slice intentionally has no unlock method or adapter dispatch.

Acceptance: file-backed single-runtime storage, atomic job transitions/audit,
durable startup epochs, unknown jobs/persistent blocks on restart, foreign-owner
rejection and fail-closed DB faults. This is not leases or completed B1/PoC.

## Current state

- dutkit-core::storage::SafetyJournal uses synchronous rusqlite 0.37.0 with
  bundled SQLite. Cargo.lock updated; tempfile 3.27.0 is a dev dependency.
  Registry latest rusqlite 0.43.0 requires Rust 1.89; selected graph builds on 1.88.
- One lifetime EXCLUSIVE SQLite connection; new Unix file created 0600.
  Literal file paths only, no in-memory DB or URI interpretation. Caller must
  select/check a private runtime directory; existing files are not chmod'ed.
- Application/schema markers, quick_check, foreign_key_check and exact persisted
  logical membership checks before startup epoch/recovery. No migration or
  topology reload. Foreign/future/corrupt topology does not get overwritten.
- Queued/running jobs reserve a physical group; different groups remain usable.
  IDs do not authorize a different principal. Trusted JournalContext is not
  deserialized user input; authentication/policy/lease/identity are NOT implemented
  by storage, and must precede any future adapter dispatch.
- Durable queued/start/finish/cancel transitions plus typed metadata audit in
  one transaction. Duplicate start cannot replay dispatch. Running cancel is BUSY;
  queued cancel is idempotent. Only trusted safe adapter completion frees reservation.
- Unknown/cleanup-failed completion or restart of queued/running work persists
  outcome_unknown and a block with immutable reason/revision. Late success,
  repeated restart or new queue cannot clear it. No unlock or physical I/O exists.
- Audit stores UTC Unix ms and bookkeeping duration, trusted principal/request
  IDs and logical job/device/group IDs/action/result. It takes no raw payload,
  selector or local identity. Recovery is a system audit action.
- Binaries remain failure stubs. No service/socket, credentials, SSH or devices
  touched. Test DBs are disposable ignored target/ directories, not tracked data.
- Current continuation is uncommitted; user commit request applied to prior slice.

## Verification evidence

- Initial `cargo test -p dutkit-core --test safety_journal`: compile RED E0432
  for missing storage module. Dependency graph compiled on exact Rust 1.88.0.
- Runtime RED found startup PRAGMA busy misclassification (fixed); separate
  regressions proved foreign sqliteforeign table wrongly accepted by SQL LIKE,
  missing FK validation, and unsafe 0644 default file creation. All corrected.
- `cargo test -p dutkit-core --test safety_journal --locked`: PASS, 21 tests,
  including competing threads/connections, actual child process::exit without
  destructors, foreign owner/SQL injection, queued cancellation, late success,
  persistent block/restart, trigger-injected write failures and rollback,
  foreign/future DB preservation, topology changes, sequence overflow, Unix modes.
- `python3 .agents/scripts/check.py`: PASS documentation/structure, fmt, Clippy
  (`--workspace --all-targets --locked -- -D warnings`) and all 48 Rust tests.
- `python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'`: PASS, 4 tests.
- `cargo build --workspace --release --locked`: PASS, including bundled SQLite C
  build, on local Linux x86_64 / exact Rust 1.88.0. No OS packages installed.
- `git diff --check`: PASS. Source/diff reviewed; new storage module, tests,
  ADR and this handoff are untracked deliverables until a later authorized commit.
- No TTL/lease tests yet, no claim of full recovery/physical stop acceptance.
- Coverage %, aarch64/GitHub Actions, power loss, real MCP clients, transports,
  SSH/hardware/lifecycle or dependency vulnerability audit not verified.

## Open decisions / blockers

- Reconciliation design is agreed; still implement local peer authentication,
  immutable confirmation and mock safe-stop evidence before exposing any unlock.
- Authentication/provisioning/revocation and actual MCP client versions remain
  open before B2; rmcp is still not linked or transport-tested.
- UART ownership/privacy/cursor reset and test-exchange jobs/dedup remain open.
- Full supported distro matrix, DB backup/migration/rollback, dependency audit
  and production runtime-directory protections remain unverified.

## Next step

Implement transactional group leases and membership/capability/observation/startup
snapshots on this same connection, trusted principal/role context and fake-clock
TTL/renew/release. Ensure expiry/release cannot free a running or blocked group.
Serialize observation changes and validate/start with lease operations before
connecting mock adapter I/O. Do not expose journal record_* as authorized commands.
Keep storage on a dedicated blocking worker when async transports arrive.
No public repository or push until accepted PoC.
