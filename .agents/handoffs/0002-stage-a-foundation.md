# Stage-A foundation

Status: in progress
Date: 2026-12-01
Base commit: 2e7c425 (changes are uncommitted; no commit permission requested)

Historical handoff. On the next owner request this slice was committed locally
as 23f3b5a. Continue from [handoff 0003](0003-resource-model.md); the statements
below describe the original pre-commit session, not the current checkout.

## Scope and acceptance

Continue from handoff 0001. Owner explicitly approved local mock-only PoC:
one gateway, authenticated CLI/HTTP/real rmcp MCP, inventory, group leases,
bounded UART logs, CLI/MCP contention and expiry/restart recovery. Hardware,
SSH deployment and lifecycle are outside PoC. No repository creation or push.
Owner accepted the basis of ADR 0001; reconciliation procedure remains pending B1.

Bounded A acceptance: five crates and reproducible toolchain/lockfile; strict
configuration and input DTOs, role/capability policy, deterministic mock faults,
clock abstraction, no hardware access. No claim that all A or PoC is complete.

## Current state

- Workspace created: protocol/core/hardware/daemon/CLI. Rust 1.88.0, MSRV 1.88,
  edition 2024. All packages set publish=false. Cargo.lock must be included in
  any later authorized commit; it is currently an untracked deliverable.
- Config validates the specification example without opening devices. Rejects
  unknown/duplicate fields, IDs/selectors, incompatible capabilities, invalid
  bounds/non-loopback binds; safe generic errors do not echo raw values.
- Protocol: acquire/read inputs and safe error codes, not a complete public API.
  IDs are provisionally ASCII alphanumeric/underscore/hyphen, length 1–128.
- Role/action/kind/capability policy; operator does not inherit tester. This is
  not authentication/lease/identity enforcement and must not be used as such.
- Mock reads an immutable binary fixture with limit/identity checks and injected
  offline/timeout/outcome_unknown. No retry; no ring buffer or real device I/O.
- Manual and process-monotonic clocks; no persisted UTC/restart semantics yet.
- CLI and daemon are deliberate failure stubs (stderr diagnostic, exit 1), no
  runtime commands/endpoints. CLI does not depend on core/hardware or SQLite.
- CI matrix configured for native ubuntu-24.04 and ubuntu-24.04-arm plus release
  builds. Existing gate already enables fmt/Clippy/locked tests when workspace exists.
- Product status, agreed scope, ADR basis and technical baseline documented in
  doc/poc.md, doc/stage-a.md, doc/adr/0001-resource-model.md and ADR 0002.
- Initial git status was clean; no unrelated work observed. No commits/push/remotes created.

## Verification evidence

- Registry metadata: serde 1.0.229 MSRV 1.56, serde_json 1.0.154 MSRV 1.71,
  serde_yaml_ng 0.10.0 MSRV 1.64; exact direct versions pinned in Cargo.toml.
  rmcp 3.12.0 advertises MSRV 1.88; candidate only, not linked or transport-tested.
- rustup installed exact 1.88.0 after the first command timed out during download;
  retry with a longer timeout completed. No system services or devices changed.
- TDD compile RED: `cargo test --workspace` failed E0432 for missing protocol/mock
  types; implemented those types and corrected a missing Hash derive.
- `cargo test --workspace --locked`: PASS, 19 integration tests (11 core, 6
  protocol, 2 hardware), zero failures. `cargo fmt --all` completed.
- `python3 .agents/scripts/check.py`: PASS documentation/structure, fmt, Clippy
  (`--workspace --all-targets --locked -- -D warnings`) and all 19 Rust tests.
- `python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'`: PASS, 4 tests.
- `cargo build --workspace --release --locked`: PASS on local Linux x86_64,
  Rust 1.88.0. Python subprocess smoke check of both target/release binaries:
  exit 1, empty stdout, explicit "not implemented yet" stderr, all assertions pass.
- `git diff --check`: PASS. Final diff/source review completed; untracked
  workspace files are part of the deliverable, not included in git diff --stat.
- `cargo llvm-cov --version`: unavailable; coverage percentage not measured.
- No local aarch64, GitHub Actions, real MCP client, HTTP/CLI end-to-end, SQLite,
  concurrency/recovery, PTY, SSH, hardware or lifecycle acceptance performed.

## Open decisions / blockers

- Reconciliation procedure, SQLite crate, group config schema before B1.
- Authentication/provisioning/revocation, MCP client versions and rmcp
  compatibility spike before B2. Transport envelope/OpenAPI not implemented.
- UART ownership/privacy/cursor reset semantics before collector work.
- Full supported distro matrix not selected. ADR 0002 records an implemented,
  reversible baseline, not owner approval of all future dependencies/contracts.
- Group topology/identity generation and selector ambiguity across physical
  interfaces are not proven by static duplicate-selector checks.

## Next step

Review doc/stage-a.md and ADR 0002; finish A device definition/observation/group
types against accepted ADR 0001, then agree B1 reconciliation and SQLite before
implementing transactional leases/recovery. Keep mock runtime config separate
from real selectors; never turn config validation into device activation.
Do not silently expand PoC to hardware/SSH/lifecycle or publish before acceptance.
