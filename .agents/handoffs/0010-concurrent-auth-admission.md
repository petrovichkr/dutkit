# Concurrent authenticated admission

Status: complete
Date: 2026-12-02
Base commit: 844fdf7

## Scope and acceptance

The test-only HTTP/MCP probe exposed incidental authority-lock contention:
one acquire could fail with Unavailable before reaching core. Do not mask this
with retries. Admit concurrent readers without blocking the async executor,
retain serialized credential mutation and fail-closed callback-panic handling.

## Current state

- Authority uses RwLock: admission try_read and dispatch read-lock can coexist;
  issue/revoke/change_role require exclusive write-lock.
- Explicit atomic poison marker preserves callback-unwind failure semantics:
  standard RwLock does not automatically poison reader panics.
- Normal authenticated admission can queue behind a running authenticated turn.
  Writer contention remains fail-closed/nonblocking; it is not replay permission.
- No changes to public provisioning, revocation stop semantics or authority APIs.

## Verification evidence

- RED: deterministic admission regression failed with Core(Unavailable) before fix.
- GREEN: `cargo test -p dutkitd --lib --test auth --test authenticated_worker --locked`:
  PASS, 13 unit + 6 auth + 6 bound-worker tests. Includes sharing during dispatch,
  writer contention, queued revoke/downgrade and explicit panic poisoning.
- A stale old test expected validation to fail during a reader turn; updated to
  require successful shared admission while still asserting write-lock exclusion.
- `python3 .agents/scripts/check.py`: PASS docs, fmt, Clippy and all 160 Rust
  tests in the combined working tree, including 9 test-only transport cases.
  Simultaneous HTTP/SDK acquire now has one winner and one BUSY without retries.
  External MCP client acceptance is still absent.

## Open decisions / blockers

Trusted authority mutations still block and need a blocking/local-control path.
Production authentication/provisioning and long-running UART remain undecided.

## Next step

Run the full gate and finite repeated simultaneous HTTP/MCP race checks, then
commit this fix and continue CLI/probe, ring/virtual PTY and Docker verification.
