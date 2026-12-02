# Documentation map

DutKit has a verified local mock HTTP/MCP/CLI PoC and bounded software continuations.
No complete implementation stage has been accepted yet.

## Sources and status

| Document | Purpose | Status |
|---|---|---|
| [Specification v1.4](dutkit-spec.md) | Target product requirements, including four composable roles and NAT acceptance | Normative requirements; not a list of working features |
| [Roadmap](roadmap.md) | Stages, open decisions and publication boundary | Planning |
| [labgrid review](labgrid-review.md) | Source-backed architectural research | Static research, not a hardware validation |
| [ADR 0001](adr/0001-resource-model.md) | Resource groups, state and recovery | Basis accepted by owner; implementation incomplete |
| [ADR 0002](adr/0002-stage-a-baseline.md) | Toolchain/dependency baseline | Implemented baseline; proposed for further development |
| [PoC scope](poc.md) | Mock-only acceptance boundary | Agreed by owner; not completed |
| [Stage A](stage-a.md) | Foundation behavior, tests and limits | First bounded slice, not a running service |
| [ADR 0003](adr/0003-sqlite-safety-journal.md) | SQLite and local reconciliation design | Accepted; internal mock recovery only, no operator socket |
| [ADR 0004](adr/0004-deployment-roles-and-nat.md) | Composable gateway/compute/workstation/bastion roles and NAT routes | Owner-accepted requirements; no end-to-end implementation |
| [Topology illustration](assets/nat-engineer-workstation.png) / [SVG source](assets/nat-engineer-workstation.svg) | Engineer on a separate workstation, three independent NATs | Target topology; example ports, not a working deployment |
| [LAN client/server illustration](assets/lan-client-server.png) / [SVG source](assets/lan-client-server.svg) | Baseline LAN: workstation → SSH compute; compute → restricted SSH gateway with local MCP forwarding | Target topology; not an end-to-end implementation |
| [Stage B1](stage-b1.md) | Safety journal, audit and persistent blocks | First bounded storage slice |
| [Group leases](group-leases.md) | Current-role policy, TTL, snapshots and durable start | Internal core; no network authentication |
| [Mock worker](mock-worker.md) | Serialized bounded fixture reads and durable settlement | Initial internal worker slice; see continuations below |
| [Inventory](worker-inventory.md) | Redacted group/lease/availability projection | Internal worker, read-only |
| [Internal authentication](internal-authentication.md) / [mock recovery](mock-reconciliation.md) | Credential freshness and exact-plan local control | Implemented internals, no public provisioning/operator socket |
| [ADR 0005](adr/0005-internal-auth-and-recovery-seams.md) | Internal auth/recovery seams | Proposed for product; implemented reversible baseline |
| [CLI validation](cli-config-validation.md) | Local read-only config validation | Implemented; network commands documented below |
| [MCP compatibility](mcp-compatibility-spike.md) | Official SDK/network probe | Test-only; external clients not accepted |
| [Byte ring](byte-ring.md) | Bounded retention and virtual PTY | Mechanics only, not a UART collector |
| [Storage ownership](storage-ownership.md) | Linux pre-SQLite startup arbitration | Sidecar plus retained EXCLUSIVE locking, private directory still required |
| [Docker checks](docker-tests.md) | Isolation and source provenance | Source-build gate passed, 216 Rust tests; not LAN/NAT acceptance |
| [Product gateway](http-mcp-cli.md) / [client acceptance](client-acceptance.md) | Protected-file auth, shared HTTP/MCP/CLI | Real mock gateway and OpenCode/Codex verified; UART/operator/lifecycle incomplete |
| [ADR 0006](adr/0006-poc-auth-policy-and-uart.md) | PoC auth/operator/UART decisions | Owner-accepted requirements; partially implemented |
| [ADR 0007](adr/0007-toml-configuration.md) | TOML-only main configuration | Owner-approved format; strict parser and fixtures migrated |
| [Quickstart](quickstart.md) | Actual private mock setup and commands | No hardware, host service installation or signed release distribution |
| [Credentials](credential-admin.md), [UART](uart-logs.md) / [exchange jobs](uart-exchange.md), [operator socket](operator-socket.md) | Local PoC continuation | Actual binaries and common worker paths tested; physical collection absent |
| [Topology plans](topology-plans.md), [managed lifecycle](managed-lifecycle.md), [SSH acceptance](topology-acceptance.md) | E/E2 bounded software work | Topology plans, approved private-file apply; actual isolated transport evidence separately scoped |
| [Debug status](debug-status.md) | Shared read-only status endpoint | Explicit mock service state only, no physical/debug-service probe |
| [Timed mock collector](mock-uart-collector.md), [gateway diagnostics](gateway-diagnostics.md) | Hardware-free C/E continuations | Fresh file authority per append/dispatch; no physical UART or implicit host changes |
| [Generated template acceptance](generated-template-acceptance.md) | Actual CLI-generated SSH/systemd validation | OpenSSH effective policies and static systemd verifier; not runtime VM installation |
| [Local doctor](local-doctor.md) | Explicit current-machine read-only checks | Named bounded subprocesses; no implicit SSH/device/service changes |
| [Debian VM acceptance](vm-acceptance.md) | Actual isolated guest systemd/mock lifecycle | Manual fixture installation, not product installer or physical/udev acceptance |
| [ADR 0010](adr/0010-release-trust-and-migration-policy.md) | Release trust and migration policy | Proposal only; owner decisions required before product upgrade implementation |
| [Open contracts](open-contracts.md) | Specific owner decisions still needed | Questions, not approved defaults |

The Russian specification is currently the authoritative requirements document.
English README and agent instructions summarize it. Do not silently resolve a
contract conflict by choosing one summary; raise it and update the source.
New ADRs use the [template](../.agents/templates/adr.md). Acceptance of a design
and verification of its implementation are separate events.

## Before public publication after PoC

- Run the agreed PoC acceptance criteria and record actual results and limitations.
- Make the README describe what runs, with reproducible start/demo commands.
- Label planned capabilities separately from tested ones in the specification.
- Reconcile ADRs with the implementation, retaining honest proposal/acceptance
  status and documenting alternatives and consequences.
- Prepare an English public documentation set, specifying which language version
  is authoritative; keep the Russian source if useful.
- Keep labgrid attribution and the pinned research references.
- Publish reusable agent instructions/checks; review session handoffs individually
  for relevance and machine-specific information.

Use only `doc/` for product documentation; `.agents/` contains agent workflows.
The next implementation session starts with the
[current handoff](../.agents/handoffs/0017-remaining-software.md), then the
[implementation baseline](../.agents/handoffs/0006-mock-worker.md).
