# Documentation map

DutKit is in the design phase. No implementation stage has been accepted yet.

## Sources and status

| Document | Purpose | Status |
|---|---|---|
| [Specification v1.3](dutkit-spec.md) | Target product requirements, including full MVP | Normative requirements; not a list of working features |
| [Roadmap](roadmap.md) | Stages, open decisions and publication boundary | Planning |
| [labgrid review](labgrid-review.md) | Source-backed architectural research | Static research, not a hardware validation |
| [ADR 0001](adr/0001-resource-model.md) | Resource groups, state and recovery | Proposed; owner approval pending |

The Russian specification is currently the authoritative requirements document.
English README and agent instructions summarize it. Do not silently resolve a
contract conflict by choosing one summary; raise it and update the source.
New ADRs use the [template](../.agents/templates/adr.md). Acceptance of a design
and verification of its implementation are separate events.

## Before public publication after PoC

- Agree on PoC acceptance criteria and record actual results and limitations.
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
[bootstrap handoff](../.agents/handoffs/0001-implementation-start.md).
