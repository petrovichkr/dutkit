# Documentation map

DutKit has a stage-A foundation and partial B1 journal/group leases/mock worker.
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
| [ADR 0003](adr/0003-sqlite-safety-journal.md) | SQLite and local reconciliation design | Accepted; socket/unlock not implemented |
| [ADR 0004](adr/0004-deployment-roles-and-nat.md) | Composable gateway/compute/workstation/bastion roles and NAT routes | Owner-accepted requirements; no end-to-end implementation |
| [Topology illustration](assets/nat-engineer-workstation.png) / [SVG source](assets/nat-engineer-workstation.svg) | Engineer on a separate workstation, three independent NATs | Target topology; example ports, not a working deployment |
| [LAN client/server illustration](assets/lan-client-server.png) / [SVG source](assets/lan-client-server.svg) | Baseline LAN: workstation → SSH compute; compute → restricted SSH gateway with local MCP forwarding | Target topology; not an end-to-end implementation |
| [Stage B1](stage-b1.md) | Safety journal, audit and persistent blocks | First bounded storage slice |
| [Group leases](group-leases.md) | Current-role policy, TTL, snapshots and durable start | Internal core; no network authentication |
| [Mock worker](mock-worker.md) | Serialized bounded fixture reads and durable settlement | Internal library only; transports/reconciliation/hardware not implemented |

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
[current handoff](../.agents/handoffs/0007-deployment-roles.md), then the
[implementation baseline](../.agents/handoffs/0006-mock-worker.md).
