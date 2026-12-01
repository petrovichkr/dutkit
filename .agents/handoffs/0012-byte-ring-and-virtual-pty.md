# Bounded byte retention and virtual PTY mechanics

Status: complete
Date: 2026-12-02
Base commit: fdc9135

## Scope and acceptance

Independent stage-C mechanics only. Retain at most 1 MiB, bound reads to protocol
ReadLimit, preserve arbitrary binary/UTF-8 bytes, detect overwrite/reset/foreign
cursors, reject sequence overflow atomically and never leak payload in Debug.
No public UART contract, collector or physical device/operation is introduced.

## Current state

- `dutkit-hardware::buffer`: fixed-size storage, O(min(input, capacity)) append,
  opaque process-local instance/reset scoped cursors and untrusted ReadChunk.
- Explicit reset invalidates cursors without rewinding absolute sequence; no
  automatic owner-change privacy policy or secure-erasure claim.
- Linux virtual PTY test uses safe rustix 1.1.6 APIs (dev dependency only), raw
  mode on its own newly allocated pair, bounded poll and binary/UTF-8/device-data
  input. No arbitrary serial path or physical USB is opened. No Python required.
- Worker fixture read remains the existing prefix read, not this ring/collector.

## Verification evidence

- `cargo test -p dutkit-hardware --locked`: PASS, 14 tests (2 unit, 8 buffer,
  3 mock, 1 virtual PTY); no ignored tests or sleep/retry.
- `python3 .agents/scripts/check.py`: PASS docs, fmt, Clippy and all 160 Rust
  tests in combined tree.
- `python3 tests/docker/runtime.py`: PASS, all 160 tests/21 executables plus CLI
  help and JSON validation, including native PTY test. Non-root/no mounts/network
  none. Host compiled source snapshot, container runtime evidence, NOT source
  build. Report: /tmp/opencode/dutkit-runtime-n_zc8ksl/report.json.
- `git diff --check`: PASS. Host and container Linux x86_64 only.

## Open decisions / blockers

Public cursor encoding/restart epoch, lease privacy/collection, DTR/RTS, test jobs
and idempotency remain open. No production UART adapter, timeout/cancel/unplug
behavior or actual board verified. PTY is not hardware or target OS acceptance.
Neither C, local PoC nor MVP is complete.

## Next step

Commit Docker tooling/provenance and update the current continuation entry point.
Obtain owner decisions in doc/open-contracts.md before exposing product UART,
credentials, operator socket or lifecycle syntax. Do not start hardware work.
