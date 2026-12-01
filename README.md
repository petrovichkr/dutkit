# DutKit

A Rust service for a distributed embedded-development lab. Four composable roles
define the target topology: `gateway` owns hardware, `compute` runs the AI agent,
builds and tests, `workstation` is the engineer's machine, and `bastion` connects
NAT-hidden participants over OpenSSH. One host may perform multiple roles.
CLI and MCP are the planned interfaces for lab operations.

**Status: early implementation (stage A and partial B1).**
A five-crate workspace provides tested
configuration/DTO validation, explicit resource groups, device definitions/observations,
policy, clocks, and a deterministic mock adapter. A daemon-owned SQLite safety
journal persists job transitions, audit metadata and fail-closed recovery blocks;
group leases with TTL/snapshots and current-role checks now share that journal.
A dedicated mock-only worker now executes bounded fixture reads with async handles,
post-commit TTL checks and durable settlement before replies. No real device I/O
or transport endpoints are wired yet.
The CLI and daemon are failure stubs, not a running service. Release binaries
and verified hardware support are not available. The planned repository is `petrovichkr/dutkit`.
Publication is deferred until the PoC.

## Planned capabilities

**Architectural foundation:** gateway is the MCP/API tool server and compute is
its client. SSH is a restricted transport, not general access to gateway. In LAN,
compute initiates SSH/local forwarding to gateway. Behind independent NATs,
gateway reverse-forwards MCP/API to bastion; compute reverse-forwards its SSH
endpoint and locally forwards gateway MCP/API. Workstation connects to compute
directly or through bastion. Machine forwarding credentials and engineer SSH
credentials have separate permissions; MCP/API authentication remains mandatory.

- `dutkitd`: device registry, leases, jobs, audit trail, and hardware adapters.
- `dutkit`: standalone CLI, structured JSON output, and installation lifecycle.
- MCP Streamable HTTP and HTTP API backed by shared authorization and core logic.
- Simulator-first development: inventory, leases, bounded UART logs, approved
  UART test exchanges, and debug-service status.
- Later stages: flashing, power control, and USB/IP with separate acceptance.

```text
Compute: dutkit / MCP client
              │ HTTP over loopback SSH forwarding
Gateway:     dutkitd → policy → registry/leases/jobs → adapters → boards
              └── SQLite / audit
```

`dutkitd` owns hardware access; CLI and MCP use the same service. For the proposed
MVP, one gateway is the authority for its resources. Gateway federation and
global scheduling remain outside the defined architecture.

The engineer can work at gateway, compute or a separate workstation. Required
NAT routes keep engineer-to-agent SSH separate from agent-to-hardware MCP/API;
only bastion's SSH endpoint is public. These are target MVP requirements, not
implemented features. The agreed local PoC does not establish NAT support.
See the [separate-workstation illustration](doc/assets/nat-engineer-workstation.png)
and [role/topology decision](doc/adr/0004-deployment-roles-and-nat.md).

## Documentation

The specification and initial design notes are currently in Russian.
See the [documentation map](doc/README.md) for their status and authority.

- [Specification v1.4](doc/dutkit-spec.md) — product requirements.
- [labgrid review](doc/labgrid-review.md) — source-backed findings and applicability.
- [Resource architecture](doc/adr/0001-resource-model.md) — group leases and
  fail-closed recovery accepted; [local reconciliation design](doc/adr/0003-sqlite-safety-journal.md)
  agreed, not yet implemented.
- [Agreed PoC scope](doc/poc.md) and [stage-A foundation](doc/stage-a.md).
- [First B1 storage slice](doc/stage-b1.md) — guarantees and remaining boundaries.
- [Group leases/core boundary](doc/group-leases.md) — TTL, ownership and recovery tests.
- [Serialized mock worker](doc/mock-worker.md) — bounded dispatch, shutdown and worker-loss behavior.
- [Roadmap](doc/roadmap.md) — implementation stages and acceptance criteria.
- [Contributing](CONTRIBUTING.md).

## Why a separate project?

This project is inspired by [labgrid](https://github.com/labgrid-project/labgrid),
a mature Python library and infrastructure for remote board control. Its resource
model, board ownership, and failure-handling patterns inform our design.
This project's requirements target Rust binaries, first-class CLI/MCP interfaces,
outbound SSH tunnels from behind NAT, and gateway-side execution. We draw on labgrid's
architectural experience; compatibility with labgrid is not claimed.

## Development and agent workflow

Start with [AGENTS.md](AGENTS.md) and the [agent workflow guide](.agents/README.md).
The [current handoff](.agents/handoffs/0007-deployment-roles.md) captures architecture
decisions and Docker test availability; the [implementation baseline](.agents/handoffs/0006-mock-worker.md)
records runtime progress, verification evidence and open contracts.
Build the foundation with `cargo build --workspace --locked` (Rust 1.88.0).
The workspace boundaries follow §4 of the specification.

Run the repository checks from its root:

```sh
python3 .agents/scripts/check.py
```

This checks documentation links, repository structure, formatting, Clippy,
and locked workspace tests. CI is configured for native Linux x86_64/aarch64 builds.
Hardware and deployment acceptance are separate from these local checks.

## License

Copyright 2026 petrovichkr and DutKit contributors.

Licensed under the [Apache License, Version 2.0](LICENSE), including its explicit
patent-grant and patent-termination provisions. No labgrid source code is included;
labgrid is licensed under LGPL-2.1-or-later.
