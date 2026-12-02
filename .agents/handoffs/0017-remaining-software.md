# Remaining hardware-free software continuation

Status: active integration, not yet published as a complete follow-up
Date: 2026-12-02
Verified published baseline: a74e929

## Active objective and boundaries

Continue implementing and testing roadmap stages that do not require physical
hardware. The owner requires autonomous execution, no interactive questions
except genuine blockers, and commit/publication with AI co-authorship when
stopping. Delegation and isolated Docker testing are authorized. Do not stop
merely because one slice or initial publication finished.

No physical devices, DTR/RTS, flash/reset/power, host SSH/firewall/services,
foreign Docker resources or implicit host executors. Main configuration remains
TOML only. Preserve unrelated work and verify the full integrated tree.

## Published baseline evidence

- https://github.com/petrovichkr/dutkit, PUBLIC; a74e929 published successfully
  through the existing SSH key, without changing SSH configuration.
- HTTPS OAuth token lacked `workflow` scope, so HTTPS push was rejected; the
  workflow was not removed or weakened. Local origin remains HTTPS; command-local
  `GIT_SSH_COMMAND='ssh -o BatchMode=yes -o StrictHostKeyChecking=yes' git push
  git@github.com:petrovichkr/dutkit.git main` worked. Branch tracking is origin/main.
- GitHub Actions run 46803788123: **PASS on native ubuntu-24.04 x86_64 and
  ubuntu-24.04-arm aarch64**, including repository gate, release build and actual
  binary PoC smoke. This proves native software CI, not hardware or Debian VM support.
- Final baseline publication scan: 441 history blobs, 209 historical paths,
  208 working files, findings empty. See handoff 0016 for release binary hashes,
  Docker 343-test gate, actual OpenCode/Codex acceptance and seven transport cases.

## Follow-up slices

### Completed locally, integration gate/publication pending

- Generated SSH template acceptance: eight actual CLI host plans accepted by
  Debian 13 OpenSSH `sshd -t` and exact `-T -C` effective-policy checks. LAN/NAT,
  machine account isolation, engineer non-leakage and full co-location covered.
  Report `/tmp/opencode/dutkit-generated-s6pjjfhs/report.json`, cleanup PASS.
  Twelve new Python guards, 37 topology Python tests PASS. Commits f85cd77 (RED),
  4804a74 (GREEN). Static policy parsing is not live-session or systemd execution.
- Trusted-local inventory-to-catalog binding review: only approved logical IDs,
  Offline/Unique/Ambiguous, snapshot-borrowing handles, all-claim collision
  rejection, redacted comparisons. No discovery, readiness, activation, policy
  mutations, I/O or transport changes. Commits 22b1343 (RED), 0174622 (GREEN).
  Eight daemon tests, three hardware bridge tests, collision unit test and
  compile-fail lifetime doctest PASS; focused Clippy PASS.
- CLI `connect`: protected credentials, authorized HTTP health and official rmcp
  initialize/tools catalog compatibility; no tool invocation, profile write,
  leases or host/SSH changes. `status`: authorized health + inventory summary,
  explicitly non-atomic and not a host-service/hardware health claim.
  Commits 2d271dd (runtime RED), 4d0c54a (GREEN).
- Composite diagnostic deadline regression: two 700ms reads incorrectly
  succeeded with `--timeout 1`; 64538e6 (RED), 97a3a60 (GREEN). Overall timeout
  now covers HTTP and MCP/pagination/session cleanup; no hidden request replay.
  Current focused CLI suites: 12 network + 5 product gateway tests PASS, including
  a successful HTTP health followed by rejected MCP and secret-free diagnostics.
- CI action refs updated locally to official immutable checkout v7.0.1 and
  setup-python v7.1.0 commits after the baseline CI reported Node 20 deprecation.
  Their exact refs were resolved from official GitHub release tags. New CI run
  must verify these refs after the next integrated push.

### Additional completed integration checkpoint

- Timed source GREEN 6ecab22; file-authority regression RED 3f7e667 / GREEN
  c91ae3d: actual file-only revoke previously went unnoticed by the idle timer,
  and queued exchange could execute from a stale memory snapshot. Production now
  retains FileCredentialProvider privately in the worker and reloads it before
  authenticated command dispatch, pending exchanges and every timer append,
  outside the synchronous auth dispatch lock. No HTTP request is needed to notice
  file changes. Shutdown history regression 2751098 / GREEN fae2b93 preserves
  private retention while admitted reads drain, without adding ticks after stop.
- Nested private plans GREEN f0e146a: 12 nested integration tests and retained-FD
  replacement/budget unit tests PASS. All 17 managed CLI tests PASS, including
  actual generated systemd/sshd files applied through exact-digest PTY approval,
  repeated no-op setup and uninstall preserving foreign files/directories.
- Generated systemd verification GREEN 16eff0d: actual `systemd-analyze verify`
  accepts three generated units with empty diagnostics, rejects invalid-ExecStart
  control. Latest release rerun: eight SSH plans PASS and cleanup PASS, report
  `/tmp/opencode/dutkit-generated-aw30ialz/report.json`.
- Native full gate after these changes: **394 Rust tests PASS**, fmt and workspace
  all-target Clippy `-D warnings` PASS. Log `/tmp/opencode/dutkit-followup-native-gate.log`.
- Docker source gate: **394 Rust tests PASS**, fmt/Clippy PASS. Snapshot SHA-256
  `60a142591a63baf882bb61f3d3c380c7d624fa1ff5153417a2dee4953c39609e`;
  image `sha256:0c333483c5d5986e68644889aabd0087e50aeb77c8eb7a80ec41bda171fe3014`,
  tag `dutkit-mock-verify:f53a14552e91471ca689bef16d19661c`.
- Release build PASS. Binaries at this checkpoint:
  dutkit `4ea8a7124a102dd804951f539db2a1998780219250378bbcb625f8bb4e30b734`;
  dutkitd `e03a4af2e0e3ef34f68f8f80086c2811c44b663b31359bb51eab469896284004`.
- Expanded actual release PoC PASS: connect/status/explicit gateway doctor,
  private provisioning/revoke, timed source + renew/cursors, original privacy and
  persistent job keys. Report `/tmp/opencode/dutkit-poc-x5hieww6/report.json`.
- Actual OpenCode/Codex extended acceptance PASS on those binaries, report
  `/tmp/opencode/dutkit-clients-aqkroelf/report.json`.
- All seven SSH scenarios rerun PASS, now also actual connect/status; 14 actual
  OpenCode/Codex catalog/health completions and cleanup PASS. Report
  `/tmp/opencode/dutkit-topology-zuui0rbn/report.json`; 44 Python topology guards
  PASS. Commit a10ecdc captures diagnostics harness GREEN.
- Docker source guard now includes only VM Python, Dockerfile and exact
  `tests/vm/lab.toml`, never arbitrary TOML/images/keys/runtime JSON. Twelve Python
  Docker tests PASS, GREEN 5fd4df7. A VM guard PASS is not a guest boot PASS.

These are a verified checkpoint, not evidence for later local-doctor code or
an unfinished VM harness. Rebuild/rerun relevant checks after those integrations.

### Latest parent checkpoint (local doctor and native profile proposals)

- Local doctor RED 5ad9a7c / GREEN 794337e: explicit `--local`, fixed read-only
  process probes with injected-unit tests and actual owned fixture timeout/
  overflow tests; **10 local-doctor + 13 lifecycle-plan tests PASS**. Parent wired
  combined `--gateway --local` in network.rs. No developer-host service probes
  were run; actual guest acceptance is delegated below.
- Connect native-profile RED 02afe67 / GREEN 8b89ecd: native OpenCode V2 JSON and
  Codex TOML proposals refer to `DUTKIT_MCP_BEARER`, contain no token or blanket
  permissions, and do not write/merge any client file. Read official OpenCode V2
  MCP/config documentation before rendering fields. Actual extended acceptance
  now consumes the proposals, not only the runner's independently written config.
- Initial actual-profile run failed: the diagnostic redactor erased the literal
  non-secret environment reference. RED b5a65e9 / GREEN 3b40aa7 preserves only
  exact `Bearer {env:DUTKIT_MCP_BEARER}`; real bearers and suffixed lookalikes
  remain redacted. Sixteen Python client tests and actual OpenCode/Codex extended
  acceptance PASS: `/tmp/opencode/dutkit-clients-fkvi9ib4/report.json`.
- New native integrated full gate: **420 Rust test executions PASS**, fmt and
  workspace all-target Clippy `-D warnings` PASS. Some helper tests execute in
  multiple Rust test targets; no unique-test or coverage percentage is claimed.
- New release locked build and expanded PoC PASS:
  `/tmp/opencode/dutkit-poc-30kzsub1/report.json`.
  dutkit SHA-256 `d6322508824cbfce02edaaa419c9b2951342a871e9d63983c5e6ae0829b9a6bc`;
  dutkitd `001b89d57ddbc91b18a292714717d83223bc4a9bc47485a404dc66c5cfc71a71`.
- Docker source gate for the 420-test tree: **PASS**, fmt/Clippy and 420 test
  executions. Snapshot `4b1fe2dcae62a15f9deb395185ed752dfa8f4f208f672c6cb8f7695474df180e`;
  image `sha256:c8d71aaa4667108c4151803c17e9f2443a521137d8eaec0a471e9677176b5958`,
  tag `dutkit-mock-verify:5b974dfe6d874b2c9b7c09758e9a398b`. Later VM harness
  fixes/docs are not attributed to this snapshot.

### Active delegated ownership — do not duplicate or overwrite

- Disposable Debian 13 VM: `tests/vm/**`, `doc/vm-acceptance.md`. QEMU TCG entirely
  inside an owned networkless/cap-drop-ALL Docker container, no KVM/USB/host ports
  or mounts. Actual systemd lifecycle with product binaries and a manual test unit,
  not execution of DutKit setup. First attempt blocked at 180-second readiness:
  `/tmp/opencode/dutkit-vm-iqpsuwhb/report.json`, 56 serial bytes, no confirmed Linux
  milestones, no OOM. Cleanup PASS. Twenty-three offline guards PASS are not boot
  acceptance. Focused diagnosis fixed the fixture: explicit emulated VGA with
  display disabled permits boot; it did not relax isolation/deadline. Manual-unit
  VM acceptance **PASS** at `/tmp/opencode/dutkit-vm-timym54t/report.json`, boot
  29.71 seconds, guest Debian 13/systemd 257, actual CLI/MCP/local and combined
  doctor/restart/idempotency/privacy, cleanup PASS. Inputs are d632… / 001b… only.
  Twenty-nine offline guards PASS. Further generated transport unit execution
  acceptance is active inside the disposable guest; no product installer claim.
- Local-doctor implementation agent has finished; ownership returned to parent.
  Guest test must use the newest release binaries above and exercise explicit
  read-only local/combined diagnostics without starting a stopped service.

## Next integration

Latest transport rerun initially failed before scenarios at artifact copy because
the 16 GiB /tmp tmpfs was full. Three exact old task-owned runtime directories
were moved intact to `/var/tmp/dutkit-acceptance-archive-w814hlzs/`, preserving the
old `/tmp/opencode/dutkit-runtime-*` paths as symlinks. No artifact data was deleted
and no foreign Docker resources were touched. This storage issue is not evidence
of the cause of the earlier VM timeout. New transport rerun **PASS** on the newest
release hashes above: all seven cases, 14 actual client completions and cleanup;
`/tmp/opencode/dutkit-topology-8l3est2p/report.json`. Generated-template rerun on
the newest CLI also PASS: `/tmp/opencode/dutkit-generated-soi825gp/report.json`.

Further independent C acceptance: `tests/clients/run.py --cross-lease --timed-source`
uses real OpenCode/Codex and native proposals against actual fixed timed collection.
Growing bounded binary history and successor cursor rejection **PASS**, report
`/tmp/opencode/dutkit-clients-tcq09x6t/report.json`, using d632… / 001b… binaries.
Seventeen Python client guards PASS; TDD RED dc6e6c5. This is not a physical UART.

A read-only gap review found an additional unblocked software defect: middleware
deadline returned 504 with mutation OUTCOME_UNKNOWN even though canonical mapping
and OpenAPI specify 503. Focused repair owns http_auth.rs, canonical mapper and
CLI network regression; actual pending-handler regression required before GREEN.
It changes no public error contract, and will require fresh Rust gate/release
evidence rather than reusing the 420-test checkpoint. RED 358fd5c / GREEN a7e83dd:
actual pending-handler deadlines and CLI structured unknown outcomes PASS;
native/Docker gates **422 Rust executions PASS** before the next CLI fix.
422-test Docker snapshot `ce50f242b7590b06cc72b92e45191550bcdef70232cd3322d9052497c6b0acf6`,
image `sha256:bf11427e37837d8ea3de6241195541334cb9776f3bcb79a9fc852ba86799b059`.

Follow-up RED 90d5b92 / GREEN ad74e9f fixes CLI rejection of the already-documented
405/413 INVALID_ARGUMENT envelopes (14 network tests PASS), preserving strict
rejection of all other mismatches and no replay. The first regression fixture
incorrectly carried retryable=true; corrected it to the contract's false and
reproduced RED again before GREEN, without relaxing deserialization.

Newest release binaries: dutkit `1d433fa60a64fbebb8e02a92c449f50891768dde5f2e486674b2033d73bcaa12`;
dutkitd `9b1e299ec39b9771b767ee75c7ff6b03898bc10c0375f90a40fe05ed3fe851f4`.
Expanded actual PoC PASS: `/tmp/opencode/dutkit-poc-nx637mep/report.json`.
Real timed OpenCode/Codex PASS: `/tmp/opencode/dutkit-clients-opu304i5/report.json`.
Do not attribute the earlier VM PASS to these newer binaries before its rerun.

Independent E2 process-crash recovery acceptance is active in core lifecycle
test-only code and `doc/managed-lifecycle.md`: abrupt child exit on real apply
boundaries, released OS lock, explicit recovery and foreign preservation. No
production crash switch/API, power-loss proof or host executor is authorized.

Finish delegated slices, review invariants, run focused RED/GREEN tests and full
native gate. Rebuild release binaries and repeat PoC/client acceptance including
connect/status and timed-source privacy. Rerun Docker source gate against final
Rust sources; report snapshot hashes rather than attributing old PASS to new code.
Update public scope docs and this handoff. Scan staged files and all reachable
history, commit with the required co-author, push without force and await both
native CI jobs. Continue independent hardware-free work while checks run.

## Still unresolved (not permission to invent contracts)

Release trust root/artifact format and database migration/rollback policy require
owner decisions before a real product upgrade executor; ADR 0010 is a **proposal**,
not an accepted choice. Actual OS installer,
clean Debian VM/systemd/udev lifecycle, running generated transports and physical
adapters remain separate work. Collect nonblocking questions for the eventual
user report; keep progressing on independent work rather than asking early.
