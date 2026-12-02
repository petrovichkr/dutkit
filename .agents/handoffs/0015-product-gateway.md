# Product mock gateway: file auth, HTTP/MCP and CLI

Status: complete (bounded gateway slice; overall objective continues)
Date: 2026-12-02
Base commit: 877f137

## Scope and acceptance

Owner resolved seven questions in ADR 0006: OpenCode primary/Codex interoperability,
personal protected bearer files until explicit revoke, dynamic explicit operator
UID allowlist, UART private per lease/collection only during lease/overwritten
truncation. Then requested GitHub publication AFTER completed work and verification;
do not publish unfinished PoC or infer hardware approval. Ask remaining decisions
one at a time with choices; continue independent work.

## Current state

- Protected regular-file reads shared in core, mode 0600/current UID, trusted
  descriptor-walked ancestors, no symlinks/hardlinks/FIFO, bounded snapshots.
- File-backed credentials: CSPRNG issuance/source APIs, digest-only strict JSON,
  atomic role/revoke/rotation reconciliation, invalid reload fail-closed, unchanged
  snapshots shared-read (no artificial auth contention).
- Dynamic local UID verifier/grants and private descriptor-anchored runtime dir;
  no Unix operator socket or peer credential implementation yet.
- Real `dutkitd serve`: private config/fixtures/credential paths, loopback listener,
  SIGTERM/Ctrl+C drain; no physical-adapter path. Runtime FD is retained inside the
  worker-owned clock until SQLite teardown, including dropped async owner.
- Real `/api/v1` + OpenAPI, official rmcp tools/resources and legacy session owner
  guards, common DTOs and shared worker rules. HTTP middleware installs only bound
  clients/current principal; no asserted owner/role or MockControl enters handlers.
- Real CLI inventory/leases/jobs/health, protected token-file credentials, typed
  responses, exit codes, no proxies/redirects/retries. Config validation preserved.
- Raw issuance/revocation is still source-level; user-facing provisioning utility,
  UART logs, operator socket and lifecycle are following slices, not implemented.

## Verification evidence

- RED startup checkpoint 4b6705d: unresolved `dutkitd::startup` from new tests.
  GREEN same target: 3 tests PASS; private startup/port conflict/invalid config.
- File auth/operator/runtime/private files: 17 integration tests plus authority/
  policy/owner unit tests PASS. Unchanged-reload writer regression RED then GREEN.
- `cargo test -p dutkitd --test server --locked`: PASS, 3 actual server/file-auth tests.
- `python3 .agents/scripts/check.py`: PASS fmt/Clippy/locked tests; first integrated
  run 214 tests; final parent run with CLI↔MCP Initialize/Discover: 216 tests PASS.
- `cargo build --workspace --release --locked`: PASS, Rust 1.88.0/Linux x86_64.
- Real OpenCode 2.2.7/Codex 0.172.0 invoked product lab_health with verified tool
  outputs and native completed-tool events. Actual MCP acquire → CLI Bob sibling
  acquire returned BUSY/exit 4; release → CLI acquire/release passed. Report:
  /tmp/opencode/dutkit-clients-3yn3wd0_/report.json; no external inference/config writes.
- Docker source-build PASS: fmt/Clippy/216 Rust tests, offline UID 10001/network none.
  Snapshot `3c0602ec2b73b196ba4df49f8b4816b32e414027d98f6fea049f338a5f0a7ee7`;
  image `dutkit-mock-verify:5acb7a4af56d4ac6abfda9da09fd73ed`. First attempt
  interrupted by outer 120 s limit during fetch; second completed without an outer
  timeout, unchanged bounded runner. Exact image provenance in doc/docker-tests.md.
- Snapshot harness RED 02b6961 then 10 Python tests GREEN: include only client
  harness `.py`, not tokens/config artifacts. Client harness 13 tests PASS.

## Open decisions / blockers

No unresolved basic auth choice blocks B2 now. Missing implementation is not
hardware readiness. Operator socket/path/peer/approval, UART public cursor reset,
test jobs/idempotency and E/E2 host/role/release choices remain. Do not mark B2/PoC
accepted before complete applicable evidence, or publish until owner's condition.

## Next step

Commit integrated green gateway with exact final test/Docker evidence; continue
provisioning utility, per-lease mock UART logs and local operator procedure, then
the independent D/E/E2 software slices. No physical devices or host services.
