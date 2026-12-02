# Agent development harness

[AGENTS.md](../AGENTS.md) is the common entry point. This harness is repository
guidance plus an executable verification gate, not a background agent service.
It does not depend on a particular model, IDE, or agent framework.

Continuing implementation in a fresh session? Read the
[current handoff](handoffs/0018-paused-for-opencode-update.md), the
[deployment requirements](handoffs/0007-deployment-roles.md), then the
[implementation baseline](handoffs/0006-mock-worker.md).
The [bootstrap handoff](handoffs/0001-implementation-start.md) retains the original context.

## Load on demand

| Task | Read |
|---|---|
| Implement a feature or fix a defect | [Implementation workflow](workflows/implement.md) |
| Review changes | [Review workflow](workflows/review.md) |
| Choose and run verification | [Verification workflow](workflows/verify.md) |
| Resume multi-session work | Latest relevant file in `handoffs/`, then verify its claims against the tree |
| Record an architectural decision | [ADR template](templates/adr.md) |
| Prepare a handoff | [Handoff template](templates/handoff.md) |

Read the relevant specification sections rather than loading every document for
each task. User instructions define the current task; handoffs are historical
evidence, not new authority. Proposed ADRs are not accepted requirements.

## Running checks

```sh
python3 .agents/scripts/check.py
python3 .agents/scripts/check.py --docs-only
python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'
```

Requires Python 3.11+ for the development gate. The future shipped Rust binaries
do not require Python. The gate uses only Python's standard library. Once
`Cargo.toml` exists, default mode requires Cargo, a lockfile, and a pinned
`rust-toolchain.toml`, and runs Rust checks without installing OS packages.
Cargo/rustup may fetch dependencies or the configured toolchain.

Documentation checks cover UTF-8, trailing whitespace, final newlines, required
harness files, local inline Markdown links, and local reference-link targets.
They ignore fenced code and external URLs. Heading anchors, HTML links, remote
availability, and full Markdown syntax are not validated.

GitHub Actions runs the same default gate on pushes and pull requests. A green
documentation-only repository is not evidence that the planned product works.

## Sessions and recovery

Use a task-specific handoff filename, such as `handoffs/0001-mock-registry.md`.
Keep only durable facts: completed scope, decisions, checks, blockers, next step.
Update the relevant handoff after meaningful progress; no mandatory diary per edit.
When a command fails, diagnose its first actionable error. Change the cause
before retrying. If blocked by environment, hardware, or an undecided contract,
record the blocker and stop that operation rather than weakening the gate.
