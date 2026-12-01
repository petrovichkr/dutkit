# Implementation workflow

1. **Inspect.** Read status/diff, relevant specification sections, existing
   interfaces and tests. Identify whether the task is design, implementation,
   migration, or deployment. Do not scaffold unrelated stages.
2. **Scope.** List the behavior being delivered and observable acceptance cases.
   Note contract decisions requiring the owner. For an independent, reversible
   detail, state the assumption and proceed.
3. **Design.** Keep transport DTOs, core rules, and adapters separate. Use the
   mock backend first. For dependencies, check actual SDK APIs and compatible
   versions rather than inventing signatures.
4. **Implement.** Prefer a complete vertical slice. For a defect, reproduce it
   with a meaningful regression test where practical. For leases/recovery,
   test concurrency and failure before relying on the happy path. Use fake
   clocks and deterministic faults rather than wall-clock sleeps.
5. **Verify.** Follow [verification](verify.md), review the diff, and update
   affected documentation/contracts. Documentation-only changes do not need
   artificial unit tests.
6. **Deliver.** Describe observable results and actual checks. Record a handoff
   if work continues in another session. Update roadmap status only when its
   acceptance criteria are met.

For core/device work, consult specification §5–9 and the proposed resource ADR.
For API/CLI/MCP, consult §4.1 and §6. For installation/transport, consult §4.2
and §10. All implementations must satisfy §11's applicable acceptance cases.

Do not silently invent hardware profiles, authentication semantics, approval
mechanisms, or multi-gateway coordination. If these block the slice, isolate the
open decision in an ADR and complete independent work first.
