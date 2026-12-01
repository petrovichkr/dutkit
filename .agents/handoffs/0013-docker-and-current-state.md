# Docker verification and current continuation state

Status: blocked
Date: 2026-12-02
Base commit: f449542

## Scope and acceptance

Owner authorized autonomous mock-only development, local commits and delegation,
Docker isolation, but no host services/firewall/SSH changes or physical devices.
This session completed several independent foundations; the full requested
pre-hardware product readiness has NOT been reached. No stage/PoC/MVP accepted.

## Current state

- 0008: safe serialized inventory; 0009: local mock recovery and auth freshness;
  0010: corrected concurrent admission; 0011: local config CLI and official
  test-only HTTP/MCP probe; 0012: bounded byte ring/native virtual PTY mechanics.
  0014: final gate exposed/fixed Linux concurrent startup ownership, with a
  separate private sidecar that preserves SQLite POSIX locks.
- Product CLI supports config validate/help/version only; daemon is still a
  failure stub. No `/api/v1`/OpenAPI/product listener or network CLI exists.
- In-process credential/recovery seams are implemented, not public provisioning
  or authenticated Unix operator socket. No raw asserted client/control in probe.
- SDK transport candidate is pinned only in dev dependencies. Real external MCP
  client, legacy sessions/SSE isolation and public UART semantics remain open.
- Docker source-snapshot runner uses digest-pinned Rust, narrow source allowlist,
  private offline non-root runtime and source hashes. Base-image acquisition timed
  out (120/600/900s attempts); no Docker source-build PASS is claimed.
- Cached-image fallback builds an immutable source snapshot on the host offline,
  then executes collected test binaries inside Docker without network, mounts,
  devices, Docker socket or capabilities. It does NOT replace the source-build
  gate or target-host/architecture acceptance.

## Verification evidence

- `python3 .agents/scripts/check.py`: PASS docs/structure, fmt, Clippy all targets
  with `-D warnings`, all 163 Rust tests. Repeated after integration; no ignored
  cases, weakened gates or application retries. Earlier transient format/lint
  failures and real admission/startup regressions are described in prior handoffs.
  One final attempt caught the pre-existing zero-winner startup race; assertions
  were kept and the cause fixed before a new full PASS.
- `cargo build --workspace --release --locked`: PASS after final code integration.
- `python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'`: PASS, 4 tests.
- `python3 -B -m unittest discover -s tests/docker -p 'test_*.py'`: PASS, 9 tests.
- Transport probe: 20 runs × 9 tests = 180 successful executions, including
  simultaneous HTTP/SDK group acquire: one success, one BUSY, no replay.
- Startup race: 20 runs × 32 fresh/existing pairs = 640 pairs PASS, abort on first
  failure, no hidden retry. Child-process SQLite isolation regression also PASS.
- `python3 tests/docker/runtime.py`: final PASS, 163 Rust tests across 21 executables,
  CLI help and JSON validation. Native PTY included. Report/log under
  `/tmp/opencode/dutkit-runtime-gkx9zm7c/`; full hashes in doc/docker-tests.md.
  Snapshot hash 2f8424509a563c4296327536b6f1a0dcee568821c880102f3f647929e4653f8e.
- Docker Engine 29.9.3; cached base image
  sha256:8a8dfe5b70f81bddb081ca4abfdc699a47d0567f2fe4f74209de0448b95a71d5,
  Linux amd64/glibc 2.41, UID/GID 10001, exit 0, no OOM. Host Rust 1.88.0.
- Task-labelled containers/images absent after cleanup; no test networks created.
  Shared images/workloads preserved. No broad prune, host SSH/firewall/service
  changes, actual USB, flash/reset/power or repository publication/push.
- `git diff --check`: PASS. Only Linux x86_64 verified; installed Rust target is
  x86_64-unknown-linux-gnu. Native ARM, supported distro/VM, systemd/udev/kernel
  properties, LAN/NAT/co-location and lifecycle NOT verified.

## Open decisions / blockers

This is a SOFTWARE decision gate, not hardware readiness. Concrete questions are
in doc/open-contracts.md. No answer has been assumed on the owner's behalf:

1. Target MCP clients/versions and required legacy/stateless profile; credential
   provider/provisioning/revocation/expiry. Candidate protected bearer file requires
   approval. Inspector 2.17.0 requires newer Node than installed 20.20.2; not run.
2. Authorized local operator UIDs/socket/confirmation and revision-audit schema.
3. UART collection without lease, previous-owner privacy, public cursor/reset
   semantics and test-exchange jobs/idempotency. Mechanical ring is not that API.
4. Supported distros/OpenSSH and public host/role-set/profile syntax before E;
   release trust/migration rollback before E2.

Accepted requirements and narrow local PoC boundary are unchanged. Prototype
stateless config or synthetic test credentials are not approval of these choices.
No SSH demo is substituted for missing product transport dependencies. Do not
claim all independent MVP work complete or call hardware the next blocker.

## Next step

Obtain the B2 credential/client choices, then promote the verified mechanics into
real daemon startup and shared HTTP/MCP/network CLI with `/api/v1`, OpenAPI,
protected runtime directory, appropriate limits and session binding. Finish local
operator and public UART once their contracts are selected; only then follow D/E/E2.
Use Docker topology isolation for LAN/NAT tests after real interfaces exist.
Do not install services or start physical-device acceptance meanwhile.

Future hardware requires separately named board/UART/probe, approved selectors,
Linux target/VM/service identity and explicit operations. No hardware bill of
materials or flash/reset plan can be inferred from current examples.

## Self-evaluation

Accuracy 4/5: verified commands and limits, but no external-client/OS evidence.
Completeness 2/5: full requested readiness is incomplete (product B2, D/E/E2 and
topology absent); continuation needs explicit contracts, not more success claims.
Clarity 4/5: test-only/product boundaries named; many historical handoffs remain.
Actionability 3/5: reproducible commands exist, next product work awaits choices.
Conciseness 3/5: detailed evidence spans several docs; this handoff is the index.
Overall 3.2/5. Priority: agree B2 auth/clients, then operator/UART contracts and
implement actual interfaces. This is unfinished engineering, not delivery of MVP.
