# DutKit: start implementation

Status: preparation complete; implementation not started
Date: 2026-12-01
Base: initial repository preparation commit containing this handoff; use
`git log -1` and `git status --short` to establish the actual checkout.

## User decisions

- Product: **DutKit**. CLI: `dutkit`. Daemon: `dutkitd`.
- Planned GitHub repository: `petrovichkr/dutkit`, public, Apache-2.0.
- **Do not create the GitHub repository or push before PoC completion.**
  The owner explicitly deferred publication until PoC, not full MVP.
- README is English and must explicitly acknowledge inspiration from labgrid.
- Product documentation belongs in `doc/`. Prepare documentation and ADRs for
  publication based on PoC results rather than publishing drafts as implemented facts.
- Current local commit was authorized; that is not permission to publish.

## What exists

- `doc/dutkit-spec.md`: v1.3 target specification derived from the user's v1.2;
  naming/path changes are documented at its start. MCP `lab_*` names and `lab://`
  resource URIs remain unchanged deliberately.
- `doc/labgrid-review.md`: static inspection of source/docs/tests, pinned to
  commit `b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c`. No upstream code copied.
- `doc/adr/0001-resource-model.md`: **proposed**, not accepted.
- `doc/roadmap.md`: A–F implementation stages and unresolved decisions.
- `AGENTS.md`, on-demand workflows, templates, executable gate and gate tests.
- Apache-2.0 license, contribution guidance, PR template and bootstrap CI.
- No Cargo workspace, product implementation, release artifacts, hardware tests,
  services, credentials or configured remote.

## Suggested first session

Read `AGENTS.md`, `.agents/workflows/implement.md`, specification §3–6, §8 and §11,
the roadmap, and ADR 0001. Inspect the tree before assuming this handoff is current.

1. Agree on the PoC boundary and the resource-group design with the owner.
   A suggested PoC is one gateway process with mock hardware, authenticated
   CLI + HTTP + real rmcp MCP transport, inventory, exclusive group leases and
   bounded UART log reads. Demonstrate CLI/MCP contention and restart/expiry
   behavior. **This is a proposal, not an accepted scope.** Full lifecycle
   automation and hardware programming belong to later stages.
2. Proceed with independent stage-A work while clarifying contracts: choose a
   concrete stable Rust toolchain/MSRV using dependency compatibility evidence;
   create the five-crate workspace from §4, `Cargo.lock`, and toolchain file.
   Wire fmt/Clippy/tests into the existing gate and CI.
3. Implement a bounded stage-A slice: common errors/DTOs, strict config validation,
   role/capability policy and a deterministic mock adapter. Test invalid fields,
   unknown/duplicate IDs, permission failures and adapter faults. Keep the public
   PoC contract undecided where owner input is required; do not invent approval.
4. Hand off verified results, decisions and the smallest continuation. A skeleton
   compiling successfully is not completion of stage A or PoC.

## Contract questions to resolve as they become relevant

- Resource-group ADR acceptance, including how blocked resources are reconciled.
- Authentication/credential provisioning and actual target MCP client versions.
- Exact SQLite crate and persistence/recovery semantics.
- Synchronous UART test vs jobs, request deduplication after lost replies.
- UART ownership/privacy, collection without a lease, cursor resets, DTR/RTS.
- Whether PoC acceptance needs an approved SSH integration demo in addition to
  local mock tests. No target hosts or hardware have been approved.

Do not block stage A on later upgrade/uninstall design or hardware availability.
Do not start a second coordinator/federation architecture implicitly.

## Environment and verification evidence

Observed on the preparation host: Linux, Python 3.14.10, rustc/cargo 1.88.0,
rustup 1.29.3. These are observations, **not** a selected project toolchain/MSRV.
Recheck installed versions and registry compatibility before pinning dependencies.

Preparation checks:

```sh
python3 .agents/scripts/check.py
python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'
```

Result: documentation/structure passed; all four gate tests passed. Rust checks
were explicitly skipped because no workspace exists. GitHub CI and hardware/SSH
tests have not run. Gate tests use disposable repositories and a fake Cargo
executable; they do not prove Rust code or device behavior.

## Resume prompt

> Continue DutKit implementation from AGENTS.md and
> .agents/handoffs/0001-implementation-start.md. Confirm the proposed PoC scope
> and unresolved architecture decisions, and begin independent stage-A work.
> Use mock hardware first, run the repository gate, and report actual evidence.
> Keep all work local: publication is deferred until the PoC.
