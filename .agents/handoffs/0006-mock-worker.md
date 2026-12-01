# Serialized mock worker and durable read settlement

Status: in progress
Date: 2026-12-01
Base commit: 92867c8

## Scope and acceptance

Owner requested commit + continuation. Committed the verified lease slice as
local 92867c8; no push/publication. Added dedicated blocking worker, async client
handles and bounded mock-fixture read under the existing core policy/lease/journal.
No public transport/cursor/test-exchange contract, real hardware or credential
provisioning introduced. Entire PoC and B1 are still incomplete/unaccepted.

Acceptance: no dispatch after failed durable start, expiry or identity change;
post-validation-commit TTL check; durable settlement before output; bounded mailbox;
no replay on dropped reply/worker loss; DB teardown precedes shutdown completion.

## Current state

- dutkitd library exports worker::MockWorker with MockClient (typed acquire/renew/
  release/read/job/cancel) and separate local-only MockControl. No listening socket
  or service started. Both product binaries remain explicit failure stubs.
- Explicit fixtures only; missing fixtures stay offline. Unknown/duplicate IDs,
  invalid identity, oversized (>1 MiB) or non-UART payload fail before DB creation.
  No /dev, discovery, external processes or real-adapter fallback.
- OS thread owns core/SQLite/read adapters; bounded Tokio mpsc (capacity 1–64)
  and oneshot replies do not block async callers. Full mailbox rejects before
  admission with RATE_LIMITED; closed rejects with Closed.
- Core validates request policy/configured read bounds, queues/binds/starts job,
  revalidates owner/current-role assertion/lease/snapshot in dispatch_read and
  samples TTL AFTER commit immediately before a trusted synchronous callback.
  Worker refreshes mock observations before queue and before dispatch. No command
  or await interleaves validation and mock read in a worker turn.
- Fixed binary-prefix fixture read only, not UART collection/cursors. Output is
  bounded, untrusted, redacted in Debug and emitted only after durable completion.
  Mock timeout is known stopped; never generalize that to a real UART timeout.
- Dropping a reply never implies safe stop/cancellation/replay. Admitted work
  still settles. Worker loss before completion returns unknown and restart keeps
  the journal's persistent group block; no automatic restart or retry.
- Owner shutdown closes admission/drains admitted work; Drop requests stop without
  blocking executor. Completion sender lives outside unwind boundary so resource
  destruction precedes normal or lost-worker shutdown notification.
- Test-only pause/crash/identity-drift hooks are absent from release. Never expose
  MockControl/Completion/raw core or hooks through future HTTP/MCP handlers.
- Tokio pinned 1.54.1 (registry MSRV 1.85; source APIs inspected), sync production
  feature, dev rt/macros. Cargo.lock updated. Project remains Rust 1.88.0.
- Schema remains 2; no migrations or runtime DB outside disposable target/ test dirs.
  Continuation is uncommitted; user commit request applied to prior slice.

## Verification evidence

- Compile RED: missing dispatch_read (core test) and worker module (daemon tests).
- Runtime RED: worker-loss test restarted before SQLite teardown and got
  Core(AlreadyOwned). Moved completion outside catch_unwind; no poisoned state reuse.
- Runtime RED: unknown device reported DeviceOffline; added common core request
  validation for role/known ID/config limit, restoring NotFound before dispatch.
- Tests cover core post-commit TTL/callback role+owner guard; daemon integration
  on current-thread Tokio; worker test-only barriers, lost replies, admission,
  drain, unexpected identity, worker loss, failed completion and restart blocks.
- `python3 .agents/scripts/check.py`: PASS documentation/structure, fmt, Clippy
  (`--workspace --all-targets --locked -- -D warnings`) and all 96 Rust tests.
  Includes 26 core lease tests, 7 worker unit tests and 15 daemon integration tests.
- `python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'`: PASS, 4 tests.
- `cargo build --workspace --release --locked`: PASS on Linux x86_64 / Rust 1.88.0,
  including the production sync-only Tokio feature set (test hooks excluded).
- `git diff --check`: PASS; reviewed current source/diff. New daemon library,
  worker module/tests, product document and handoff remain untracked deliverables.
- Local environment remains Linux x86_64 / exact Rust 1.88.0. No sleep/retry in
  concurrency/worker-loss tests; all new device activity is in-memory fixtures.
- No real MCP client, HTTP/CLI/SSH/PTY/hardware, operator socket, power loss, ARM/CI,
  coverage or dependency vulnerability audit verified.

## Open decisions / blockers

- Authentication/provisioning/revocation, context freshness while queued and actual
  target MCP clients/versions remain open before B2; rmcp still unlinked.
- Approved local reconciliation still needs Unix peer authorization, immutable
  group/revision confirmation and mock safe-stop evidence; no unlock exists.
- UART ownership/privacy/cursor reset and test-exchange jobs/idempotency unresolved.
- Runtime-dir protections, production storage/dependency audit, migrations/backup,
  supported distros and real hardware operation lifecycle remain incomplete.

## Next step

Agree exact local operator UID authorization/socket/request contract and remote
credential/client compatibility before exposing those surfaces. Implement approved
mock-only reconciliation without remote force-unlock, or proceed with authentication
and real rmcp compatibility spike once decisions are explicit. Preserve the typed
client/control separation and worker serialization for all future handlers.
Do not treat fixture reads as completed UART logs/collector, or unit tests as an
end-to-end MCP/CLI PoC. No repository publication or push before accepted PoC.
