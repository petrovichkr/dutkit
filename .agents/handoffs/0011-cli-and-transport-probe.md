# CLI config validation and test-only official transport probe

Status: complete
Date: 2026-12-02
Base commit: b27ac3a

## Scope and acceptance

Complete the independent local CLI command from spec 4.1 and preserve official
rmcp compatibility evidence in reproducible tests without choosing provisioning,
public UART or legacy session contracts. This is not completion of B2 or PoC.

## Current state

- `dutkit config validate --file PATH`, text/JSON, no TTY, safe errors/exit 2,
  bounded regular-file UTF-8 input, common strict core validation. No selectors,
  payload or file path in results/errors. No sockets/devices/DB writes or discovery.
- CLI help/version work; network commands remain unavailable, daemon still stub.
- Clap pinned 4.6.10; official rmcp 3.12.0, Axum 0.8.8 and reqwest 0.13.5 only
  daemon dev-dependencies. No product listener or production auth format added.
- Loopback ephemeral test router `/probe/{operation}` and MCP use shared typed
  dispatch through bound AuthenticatedClient, not asserted raw MockClient contexts.
- Inventory/get/acquire/renew/release/job/cancel tools, resources, request-scoped
  auth after await, strict DTOs, Host/Origin/auth guard, bounded requests and no
  response-loss replay. No remote UART or local-control recovery exposed.
- Explicit fixture stateless profile is not approval of a product protocol mode.

## Verification evidence

- `cargo test -p dutkit --test config_validate --locked`: PASS, 4 process tests.
- `target/release/dutkit --output json config validate --file config/lab.example.yaml`:
  PASS, valid=true, 3 devices, 2 groups, JSON only on stdout.
- `cargo test -p dutkitd --test transport_probe --locked`: PASS, 9 tests; finite
  20 consecutive runs by the implementation agent: 180 test executions PASS.
- Simultaneous HTTP/SDK group acquire has exactly one success and one BUSY;
  fixed underlying auth admission contention separately in preceding commit.
- Focused Clippy `-D warnings`: PASS. `python3 .agents/scripts/check.py`: PASS
  all 160 Rust tests in combined tree, including independently prepared ring work.
- Docker offline runtime snapshot also passed all 160 tests/21 executables plus
  CLI help/config JSON; exact provenance belongs to Docker handoff. This was
  host compilation then container execution, not Docker source build.

## Open decisions / blockers

No `/api/v1`/OpenAPI, product daemon startup/network CLI or external-client
acceptance. Synthetic fixture credentials are not provisioning. Target clients
and versions remain owner's choice; current Inspector 2.17.0 requires newer Node
than installed 20.20.2 and was not installed/run. Legacy sessions/SSE isolation,
public UART privacy/cursor semantics, operator socket and lifecycle remain open.
See doc/open-contracts.md. No stage or accepted PoC scope changed.

## Next step

Finish bounded ring/virtual PTY evidence and Docker runner handoff; after owner
chooses credentials/client profile, promote shared transport mechanics to real
product HTTP/MCP/CLI with the required startup protections and OpenAPI.
