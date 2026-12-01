# Deterministic Linux runtime ownership

Status: complete
Date: 2026-12-02
Base commit: 4f32d9f

## Scope and acceptance

Final repeated gate exposed a pre-existing SQLite startup race: zero winners in
concurrent_runtime_start_has_exactly_one_winner. Preserve exactly-one acceptance,
no retries/relaxed assertions, no recovery against a live runtime.

## Current state

- Linux nonblocking flock sidecar before SQLite opens, retained for journal life.
- Separate file is essential: extra DB fd close releases SQLite process POSIX
  locks. A subprocess regression rejected that initial approach before commit.
- DB and sidecar aliases rejected; new sidecar 0600, existing permissions/data
  preserved, no sidecar unlink on release. Private runtime directory precondition
  remains; no claim of hostile-directory, distributed filesystem or daemon safety.
- SQLite EXCLUSIVE still held, schema 2 unchanged, pinned Linux rustix dependency.

## Verification evidence

- RED: final full gate produced zero startup winners; original assertion retained.
- RED: initial DB-fd advisory draft let a separate process read live SQLite after
  a rejected contender. Replaced with sidecar, never shipped that draft.
- `cargo test -p dutkit-core --test safety_journal --locked`: PASS after sidecar
  correction (final suite 24 tests), including 32 fresh/existing startup pairs,
  external-process SQLite isolation and private/foreign sidecar checks.
- Finite stress driver: 20 runs of the startup test, each with 32 fresh/existing
  pairs: PASS, 640 pairs, abort on first failure, no hidden retries.
- `python3 .agents/scripts/check.py`: PASS docs, fmt, Clippy and all 163 tests.
- `cargo build --workspace --release --locked`: PASS. Final Docker rerun is
  recorded in the current Docker handoff after integration.

## Open decisions / blockers

Protected runtime-directory selection/verification still belongs to product daemon
startup; operator/provisioning/public contracts remain unresolved. No host files
outside disposable test directories, physical devices or services changed.

## Next step

Repeat full gate and Docker runtime against this exact code, record updated hashes
and counts, commit tooling/current handoff. Continue product B2 after contract choices.
