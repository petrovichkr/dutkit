# Explicit groups and resource observations

Status: in progress
Date: 2026-12-01
Base commit: 23f3b5a

Historical handoff. On the next owner request this slice was committed locally
as 3cb34d4. Continue from [handoff 0004](0004-safety-journal.md); the statements
below describe the prior session, not the current checkout.

## Scope and acceptance

Owner requested a commit and continued implementation. Created local commit
23f3b5a for the verified first A slice, including Cargo.lock; no push/publication.
The next question explicitly approved required physical_resource_group on every
configured device, own group for standalone devices, no identity-based inference,
and rejection of duplicated selectors regardless of group.

Acceptance for this continuation: explicit groups, immutable definitions/catalog,
separate availability/identity/generation observations; strict config checks,
stable polling and changed generation on unplug/replug or identity changes.
This is not B1 leases/persistence/recovery or completed PoC.

## Current state

- Config requires the group field in all device variants. Updated §5 of the
  specification, example, existing fixtures, and ADR 0001 to reflect owner approval.
  Dev schema_version remains 1: no released/runtime config compatibility promised.
- dutkit-core::resources provides DeviceDefinition (owns approved config),
  ResourceGroup (stable sorted member IDs) and immutable DeviceCatalog.
  Membership does not merge capabilities or authorize I/O. Static duplicate
  selectors are rejected in any group; USB VID/PID comparison ignores hex case.
- DeviceObservation starts offline; unchanged polling does not increment a
  generation. Availability/identity changes increment it, including replug with
  the same identity. Overflow permanently faults the observation without wrapping.
- DeviceIdentity is bounded/validated and redacted in Debug. Observation types
  are internal only, not serialized transport DTOs.
- Observations are process-local and not yet bound to runtime device instances,
  startup epochs, leases or jobs. Ready does not clear operation uncertainty.
- CLI/daemon remain explicit failure stubs. No device activation, services,
  sockets, SQLite, hardware, SSH or credentials touched.
- Continuation edits remain uncommitted; commit request was applied to the prior
  verified slice. No unrelated changes observed after that commit.

## Verification evidence

- `cargo test -p dutkit-core --test resource_model --locked`: compile RED E0432
  for missing resources module; after implementation PASS, 7 tests.
- `cargo test --workspace --locked`: PASS, 27 Rust tests (1 core unit, 18 core
  integration, 6 protocol, 2 hardware). `cargo fmt --all` completed.
- `python3 .agents/scripts/check.py`: PASS documentation/structure, fmt, Clippy
  (`--workspace --all-targets --locked -- -D warnings`) and all 27 Rust tests.
- `python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'`: PASS, 4 tests.
- `cargo build --workspace --release --locked`: PASS.
- `git diff --check`: PASS; reviewed current source and diff. New resources.rs,
  resource_model.rs and this handoff are untracked deliverables until a later commit.
- Local environment remains Linux x86_64 / exact Rust 1.88.0.
- Coverage percentage, aarch64/GitHub Actions, runtime concurrency, persistence,
  recovery, PTY, hardware, MCP clients, HTTP/CLI end-to-end and SSH not verified.

## Open decisions / blockers

- Before B1: choose SQLite crate and agree local reconciliation authority and
  procedure. Never expose a remote force-unlock or treat device ready as cleanup.
- Before B2: credentials provisioning/revocation, actual MCP clients/versions,
  rmcp compatibility spike; the SDK remains unlinked.
- Before UART collection: ownership/privacy/cursor epoch/reset semantics.
- Before full A acceptance: review provisional ADR 0002/DTO conventions and
  current tests; no complete stage has been accepted by owner.

## Next step

Agree B1 reconciliation/SQLite, then design transactional registry/leases/jobs
and audit against accepted ADR 0001. Bind group membership, observation revisions
and startup epochs at acquire and serialize validation/start with release/hotplug.
Test concurrency, foreign ownership, expiry during noninterruptible work, failed
cleanup and restart before treating any resource as free. Preserve publication ban.
