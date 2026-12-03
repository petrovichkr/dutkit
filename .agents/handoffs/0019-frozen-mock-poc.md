# Frozen local mock PoC checkpoint

Status: frozen — development paused at the owner's request
Date: 2026-12-03
Base commit: 44328d555560482e03c1831b1b34acccbaa14c61

## Scope and acceptance

The owner stopped feature work and asked for one reproducible checkpoint of the
local mock PoC. This handoff records what is frozen, what was verified now, what
remains mock- or VM-fixture-only, and which decisions are deferred to the coming
architecture rework.

Acceptance for this checkpoint: the tree can be found, built and demonstrated
after the pause; the owner's three pending `doc/` changes (including
[ADR 0014](../../doc/adr/0014-stand-lease.md)) are preserved; no new feature,
transport matrix, hardware, API or planning work is started.

Reproduce from the repository root:

```sh
git checkout 44328d5
cargo build --workspace --release --locked
python3 -B tests/clients/poc.py --dutkit target/release/dutkit --dutkitd target/release/dutkitd
```

The smoke is self-contained: it creates a private temporary directory, issues
credentials, starts the mock daemon, and exercises CLI/HTTP/MCP paths. Everything
runs locally; no hardware, host service or network is touched.

## Current state

Product code is unchanged from `44328d5`; only documentation differs. The
committed checkpoint adds the owner's specification/roadmap edits and ADR 0014.

Working today in the mock PoC:

- TOML-only configuration, file-backed credential issue/revoke and daemon reload.
- Real authenticated HTTP, MCP (`lab_*`) and CLI over the same core; private
  runtime SQLite owned by the daemon.
- Exclusive leases keyed by `device_id` and covering that board's interface
  group, with TTL, renewal, owner isolation and conflict rejection.
- Lease-private bounded UART history/cursors and fixed mock exchange jobs with
  principal-scoped idempotency keys surviving restart.
- Local Unix operator reconciliation with peer-UID checks and exact TTY approval.
- Mock debug status, inventory projection and local/gateway doctor.

Accepted target, **not implemented today**: the minimum lease unit is the whole
named stand, including a stand of one device. ADR 0014 defines the transfer
criterion (second client only after confirmed revocation of the first client's
access; unconfirmed revocation keeps the whole stand blocked). The PoC still
leases per `device_id` group and has not demonstrated stand transfer or confirmed
access revocation.

## Verification evidence

Run now on the working tree that becomes this checkpoint (docs changed, product
code at `44328d5`):

- `python3 .agents/scripts/check.py --docs-only` — PASS, exit 0. Correct choice
  because the only changes are documentation; the full Rust gate was not rerun.
- `cargo build --workspace --release --locked` — PASS, exit 0.
- `python3 -B tests/clients/poc.py --dutkit target/release/dutkit --dutkitd target/release/dutkitd`
  — PASS, exit 0. Host Linux x86_64, release `7.3.4-3-MANJARO`.
  Binary SHA-256: `dutkit 871e7397536a4256b081f6cd5ff072332ee31b39cb66069e83f65c3a66b6ee1d`,
  `dutkitd f3e01484ed7f118517531f7ba9d78005a6d02865123db85d334666fb8731f9d2`.
  Report: `/tmp/opencode/dutkit-poc-cmyufpay/report.json`. Checks: private
  credential provisioning; read-only connect/status and doctor; observer mock
  debug status; auth/group conflict/logs/renew/owner isolation; idempotent job
  replay and parameter conflict; no history for a successor lease; restart
  invalidation; timed mock source with private cursor; admin revoke observed by
  the running gateway.
- Smoke explicitly reports not verified: physical hardware, power loss,
  LAN/NAT, systemd/udev.

Earlier verification (native Rust suites, Docker transport matrix, disposable
Debian 13 VM runs) is recorded in [handoff 0018](0018-paused-for-opencode-update.md)
against the commits and report paths listed there. Those results were not rerun
during the freeze and are not reattributed to this checkpoint's build.

## Mock-only and VM-fixture-only evidence

- Every hardware adapter is a mock. No physical board, DTR/RTS, flash, reset or
  power operation has been performed.
- The transport matrix (LAN-01, NAT-01–03, COLOC-01–03) was exercised in
  disposable Debian 13 guests. In most runs the fixture installed generated
  units/policies; only the narrow compute-only LAN unit was applied by the
  product itself. Gateway provisioning remains a fixture.
- The private mock binary upgrade/rollback and compute LAN uninstall used a
  VM-seeded installation and ephemeral test keys, not a production installer or
  trust root.
- Signed-release work is offline review/verification only; no payload execution,
  runtime DB migration, key rotation or downloader.

## Open decisions / blockers

- Stand-level lease: data model, API shape, accounting for instruments and
  access channels, and a confirmed-revocation mechanism are undecided. This is
  the first demonstration target and is deliberately not implemented before the
  freeze.
- Real hardware, host operation and any physical stand remain unauthorized.
- Full MVP is not accepted: general installer, product NAT/gateway
  provisioning, production release trust/migration, DB rollback policy and
  hardware adapters are open. ADR 0010 is only partially accepted.
- Transport matrix work is stopped at the owner's request; remaining matrix and
  fault-coverage extensions are not product acceptance.
- Historical test-harness flakiness noted in 0018: parallel OS-setup tests and one
  private-file recovery test failed intermittently and passed on rerun/isolation;
  NAT-03 `--engineer-outage` mode did not reproduce the gateway failure. None of
  these were reproduced or retried during the freeze.
- No unrelated or unfinished product changes were present at freeze time; only
  the owner's documentation changes were committed. Nothing was reset or
  reverted.

## Next step

Wait for the owner's architecture plan and new task. State for the next agent:
**Development is frozen. Do not continue the transport matrix or implementation
without a new owner task.**
