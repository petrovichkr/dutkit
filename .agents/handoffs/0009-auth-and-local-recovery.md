# Internal authentication freshness and mock recovery

Status: complete
Date: 2026-12-02
Base commit: 5e0f827

## Scope and acceptance

Independent internal B1 foundations under accepted ADR 0003; no public credential
or Unix operator protocol. Queued revoked/downgraded credentials must not create
jobs or I/O. Only exact runtime/group/block revision with local confirmation and
serialized all-member mock inspection may clear uncertainty atomically with audit.

## Current state

- In-memory opaque credentials, independent trusted authority, bound authenticated
  worker clients and generation tickets; worker fixed authority, no supplied owner.
- Authentication checked again on worker turn; lock covers bounded synchronous
  mock dispatch/settlement. Admission uses try_lock; poison/exhaustion fail closed.
- `MockClient` remains asserted-context trusted-local/test-only. Future handlers
  must receive only `AuthenticatedClient`, not authority/control/evidence/core.
- Journal reconciliation uses immutable runtime/epoch/block plan, revision CAS,
  active-group-job check, atomic recovery audit and persistent unknown job history.
- Separate local MockControl prepares/confirms plans, creates evidence itself by
  inspecting every configured group member. Fault/missing fixture/identity mismatch
  fails closed without I/O; no remote recovery method or physical device exists.
- Proposed ADR 0005 records reversible internals, not owner approval.

## Verification evidence

- `cargo test -p dutkitd --test authenticated_worker --test reconciliation --test auth --lib --locked`:
  PASS: 12 unit tests, 6 bound-client tests, 7 worker recovery tests; auth integration
  initially had 9 tests due to duplicate source import, replaced with library import
  (6 distinct auth integration tests plus 3 auth unit tests).
- Core reconciliation: 10 tests; hardware mock stop: 3 mock tests, all PASS in gate.
- `python3 .agents/scripts/check.py`: PASS docs, fmt, Clippy, locked tests;
  146 tests in the working tree including independent CLI/probe work outside this
  commit. Earlier attempts caught formatting during parallel editing, then fixed.
- Independent read-only safety review found no concrete flaw in these boundaries;
  documented trust/OS limitations remain. `git diff --check`: PASS.
- `cargo build --workspace --release --locked`: PASS before the final internal
  integration; final release build must be repeated after remaining slices.

## Open decisions / blockers

- No bearer/file/OAuth provisioning or production auth endpoint. Authority mutation
  locks block: future admin path must use blocking/local execution, not async executor.
- No Unix socket, peer UID authorization or confirmation UI. Context constructors
  still assert trusted local authority. Never expose them to transports.
- Schema 2 unchanged: recovery audit stores principal/approval request/group/job,
  not a separate applied revision column. Full approved operator procedure remains
  incomplete. No physical stop, durability under power loss or production migration
  acceptance. No stage/PoC/MVP declared complete.

## Next step

Finish reproducible test-only official rmcp/HTTP probe and CLI config validation;
run Docker isolation checks. Then bounded mechanical ring buffer work without
choosing public UART privacy/cursor semantics. Ask owner before public contracts.
