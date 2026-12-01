# Group leases and serialized core checks

Status: in progress
Date: 2026-12-01
Base commit: 31e04a5

Historical handoff. On the next owner request this slice was committed locally
as 92867c8. Continue from [handoff 0006](0006-mock-worker.md); statements below
describe the prior session, not the current checkout.

## Scope and acceptance

Owner requested commit + continuation. Committed the previously verified safety
journal as local commit 31e04a5; no push/publication. Continued B1 under accepted
ADR 0001/0003: group leases, TTL/renew/release, trusted current-role context,
membership/capability/observation/startup snapshots and atomic journal checks.
No new public HTTP/MCP contracts, hardware, unlock or credentials provisioned.

Acceptance: one group lease winner, own-lease-only operations, strict TTL boundary,
no resurrection on restart/replug, no freeing active/unknown work on expiry/release,
fail-closed observation/storage errors and current role checks at queue/start.

## Current state

- gateway::GatewayCore<C: Clock> privately owns SafetyJournal/observations and is
  serialized by &mut methods. AccessContext is trusted principal/role/request metadata,
  not deserializable tool input. Constructor starts all devices offline.
- Atomic group acquire, owner renew/release, monotonic ns deadlines (now >= deadline
  expires), renewal from now + requested TTL. Owner cleanup works after role downgrade;
  new operations/renew require current tester policy and per-member capabilities.
- Snapshot covers immutable member IDs, capability sets, observation generations and
  durable startup epoch. No configuration reload. Epoch rejects old grants even when
  clock/identity generations repeat after restart.
- queue_read creates a job/lease binding atomically; start_read rechecks owner,
  current role, TTL/group/snapshot/readiness and commits durable start. There is NO
  adapter I/O. Future worker must dispatch under the same serialized turn without
  an intervening await/release/hotplug; start_read is not an exportable I/O permit.
- Expiry/release never remove a queued/running reservation or recovery block.
  Queued work can be canceled explicitly; actual running stop is not implemented.
  Safe completion is trusted adapter evidence, not a remote input parameter.
- Any member observation change invalidates active leases; queued/running group
  jobs become unknown with persistent observation_changed block. Replug/late success
  cannot clear it. Storage failure during observe poisons core rather than using
  the old identity after rollback. Clock faults also require stopping the runtime.
- Lease transitions have metadata-only lease_audit. Expected domain rejection can
  commit expiry/invalidation evidence; storage failure rolls back and poisons core.
  Startup lease invalidation/job recovery/epoch/audit are one transaction.
- Dev DB schema 2; prototype schema 1 is rejected without migration/data changes.
  No new dependencies/lockfile changes. Runtime files remain only in test target/ dirs.
- Public CLI/daemon still failure stubs. HTTP/MCP/authentication/worker, mock adapter
  dispatch, operator socket/reconciliation, bounded UART collector not implemented.
- This continuation remains uncommitted; user commit request applied to prior slice.

## Verification evidence

- `cargo test -p dutkit-core --test group_leases --locked`: initial compile RED
  E0432/E0599 for missing gateway/ClockInvalid; after implementation all tests green.
- `cargo test --workspace --locked`: PASS, 72 Rust tests including 24 group lease tests.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS.
- Fake-clock TTL ±1 ns, concurrent clients, start/release/hotplug races, foreign
  ownership, role downgrade, epoch/replug invalidation, failed cleanup, storage
  fault injection on lease audit/job binding/expiry/observation/startup and schema-1
  preservation covered. No sleeps or actual adapter I/O in lease tests.
- `python3 .agents/scripts/check.py`: PASS documentation/structure, fmt, Clippy
  (`--workspace --all-targets --locked -- -D warnings`) and all 72 Rust tests.
- `python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'`: PASS, 4 tests.
- `cargo build --workspace --release --locked`: PASS on local Linux x86_64 / Rust 1.88.0.
- `git diff --check`: PASS; reviewed current source/diff. New gateway/leases code,
  tests, product document and handoff remain untracked deliverables until a later commit.
- Local environment remains Linux x86_64 / exact Rust 1.88.0. No hardware/SSH/PTY,
  real MCP clients, ARM/CI, physical stop, power-loss, coverage or dependency audit verified.

## Open decisions / blockers

- Preserve serialization through actual adapter start; a durable record alone
  does not prevent TOCTOU if a future transport handler dispatches later/outside core.
- Local reconciliation design approved but peer authentication/immutable confirmation,
  safe-stop evidence and unlock still absent. Never introduce remote force-unlock.
- Credentials provisioning/revocation and actual MCP clients/versions remain open
  before B2; rmcp still unlinked. UART collection/privacy/cursors and test-exchange
  jobs/idempotency remain open before those operations.
- Runtime directory protections, migrations/backup/rollback, dependency audit and
  supported distro matrix remain incomplete. No stage or PoC accepted as complete.

## Next step

Add the serialized daemon blocking worker and bounded mock read dispatch while
keeping policy/lease/identity validation and adapter start in one worker turn.
Recheck actual TTL after the durable commit, since storage latency itself may
cross the deadline; the journal marker alone never authorizes late dispatch.
Test no dispatch after expiry/identity change, failed durable start, bounded result,
safe completion and worker loss. Then implement approved local reconciliation and
resolve authentication/client compatibility before exposing HTTP/CLI/MCP.
Keep all work local: no repository publication or push before accepted PoC.
