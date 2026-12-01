# Worker inventory projection

Status: complete
Date: 2026-12-02
Base commit: b4c4151

## Scope and acceptance

Bounded B1 continuation, not completion of B1/PoC. Provide serialized inventory
without physical identities/selectors or I/O; project leases and execution
independently; preserve recovery visibility after TTL/restart.

## Current state

- `GatewayCore::list_devices/get_device` and matching `MockClient` commands.
- Internal `DeviceView`, deterministic ID order and kind filter; separate
  availability/leased/executing/reconciliation_required fields.
- Inventory checks core health/clock and policy; reads do not expire leases in
  storage, create jobs, emit audit events, dispatch I/O or clear blocks.
- No HTTP/MCP endpoint, operator socket, physical devices or new public DTO.
- Other authorized parallel slices (storage reconciliation, internal auth and
  Docker runner) are deliberately excluded from this commit and continue next.

## Verification evidence

- `cargo test -p dutkitd --test mock_worker --locked`: PASS, 17 tests, including
  two new worker inventory cases.
- `cargo test -p dutkit-core --test group_leases --locked`: PASS, 28 tests,
  including running-job/TTL/read-only audit and clock-regression cases.
- `python3 .agents/scripts/check.py`: PASS structure/docs, fmt, Clippy and locked
  workspace tests (also discovered the concurrently prepared independent tests).
  Earlier attempt failed on an unused `mut` in the reconciliation slice; fixed
  there before rerunning. No gate was disabled.
- `git diff --check`: PASS. Linux x86_64, pinned Rust 1.88.0.
- No hardware, real client, HTTP/CLI, PTY, SSH/NAT or target-OS acceptance.

## Open decisions / blockers

Authentication/provisioning/revocation and target MCP clients remain open.
Operator UID/socket and UART privacy/cursor contracts need owner decisions;
questions were sent without blocking independent internal work. No ADR proposal
has been accepted on the owner's behalf. PoC boundaries unchanged.

## Next step

Review and integrate local-only reconciliation and dispatch-time authentication
freshness, then official rmcp compatibility experiment and isolated Docker checks.
Do not expose MockControl or treat availability as permission to operate.
