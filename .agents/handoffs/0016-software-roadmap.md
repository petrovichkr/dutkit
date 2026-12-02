# Software roadmap continuation

Status: integrated software/mock slice verified; publication authorized
Date: 2026-12-02
Base commit: 0fafb61

## Owner instructions and decisions

- Continue autonomous software/mock roadmap work, no physical equipment or host
  service/SSH/firewall changes. Delegation and isolated Docker tests are authorized.
- Main configuration is TOML ONLY, without YAML fallback (ADR 0007).
- UART test exchange returns a job and requires principal-scoped exact-parameter
  idempotency keys; no side-effect replay (ADR 0008).
- First OS-specific profile is Debian 13; one topology.toml contains named hosts,
  composable roles and explicit routes (ADR 0009).
- Latest owner instruction: no interactive questions unless genuinely blocking;
  collect nonblocking questions for the final report. At stopping, commit and
  publish to petrovichkr/dutkit and include AI co-authorship. Final commit trailer:
  `Co-authored-by: GPT-6.1 Sol (OpenAI) <noreply@openai.com>`.
- No formal MVP acceptance or physical-host authorization is inferred. Publication
  must describe tested scope honestly and follow secret/runtime preflight.

## Integrated behavior

- Strict TOML parser/example and safe migration of fixtures; JSON credentials,
  fixture files, operator policy and HTTP/MCP remain unchanged formats.
- Actual credentials init/issue/revoke utility: private FD-relative storage,
  persistent flock, atomic replacement, no secret stdout/argv, explicit uncertain
  durability outcome after a published rename whose directory fsync fails.
- Lease-private binary/base64 UART logs, bounded ring/cursors, one-shot explicit
  startup mock source and trusted mock feed. No physical or timed UART collector.
- Actual local Unix operator socket and interactive CLI. Kernel peer UID, dynamic
  explicit policy per request and again inside worker apply, exact single-use
  plan/TTL, audit and preservation of foreign endpoint paths.
- Schema 3 exchange idempotency kernel + scheduled authenticated mock exchange
  worker/API/MCP/CLI. Old schema 2 rejected unchanged; no automatic migration.
  Fixed mock-loopback-v1 is opt-in in fixtures; no arbitrary commands/bytes/paths.
- D foundation: bounded synthetic inventory matching, ambiguity rejection,
  multiport/interface/serial/ID_PATH matching and snapshot-scoped opaque handles.
- E foundation: strict topology, all 256 role placements, typed route plans,
  review-only systemd/sshd templates and CLI init/setup --plan/doctor. No installers.
- E2 foundation: private managed-file manifests, backups, exact-plan approval,
  upgrade/rollback/uninstall/recovery APIs and actual interactive CLI `--apply`.
  Apply requires stdin and stderr TTYs, explicit private 0700 root and the exact
  displayed digest. No release trust or host service/package/binary executor.
- Read-only debug_status through HTTP/MCP/CLI distinguishes explicit mock service
  state from probe availability; no OpenOCD/TCP/device health probe is performed.

## Final local verification, 2026-12-02

- Prior gateway commit 0fafb61: full native + Docker source gate, 216 Rust tests;
  release build PASS. See handoff 0015 for exact Docker snapshot.
- `python3 .agents/scripts/check.py`: PASS, fmt, workspace all-target Clippy
  `-D warnings` and **343 Rust tests**. Release locked build: PASS.
- Python unittest discovery: `.agents/scripts` **7**, `tests/clients` **15**,
  `tests/docker` **11**, `tests/topology` **25**: PASS.
- Actual release binary PoC smoke:
  `python3 -B tests/clients/poc.py --dutkit target/release/dutkit --dutkitd target/release/dutkitd`
  PASS provisioning; auth/group/owner/binary logs; renew; job key replay/mismatch;
  same-principal successor privacy; restart invalidation + durable completed key;
  actual admin revocation observed by running daemon.
  Explicit mock debug status also PASS.
  Report `/tmp/opencode/dutkit-poc-05mkee0t/report.json`.
- Release binary SHA-256:
  dutkit `d11c882125e068fb04558733699260095a017b668904b2b9b92ebb5248c1378c`;
  dutkitd `234b16350c30c9b78384861d7c1b805fbe23ba32a5ecb6c6b264f67cf44d1e16`.
- Actual OpenCode 2.2.7/Codex 0.172.0 health/inventory/debug/UART/exchange PASS;
  shared principal/key resolves to one job, OpenCode acquire → real CLI BUSY,
  release then successor acquisition PASS. Uses release binaries above.
  Report `/tmp/opencode/dutkit-clients-sozio33b/report.json`.
- Actual operator CLI virtual-terminal rejection then approval PASS; socket tests
  cover peer UID, stale/replayed approval, open-connection revoke, saturation,
  oversized frames, audit and foreign path preservation.
- Managed CLI: **16 tests PASS**, including real PTY lifecycle/recovery, exact
  approval, wrong digest, EOF, stale approval and changed-bundle binding.
- Docker source build/gate: PASS, **343 Rust tests**, fmt and Clippy.
  Snapshot `96cc7431de48abd0cac85df1a40bf82625203889778adb4463eadedba0e06273`;
  image `sha256:24b1f2414f6b5533ee72a4bb04151d407a3bcd2a13ef2bbf6122f3263b186ad3`.
  This snapshot precedes the final scanner regression/fix and evidence-only edits;
  Rust product sources and release acceptance remain unchanged.
- Release LAN-01, NAT-01–03 and COLOC-01–03 Docker acceptance: **7 PASS**,
  including 14 actual OpenCode/Codex catalog/health completions. Real nft NAT,
  ingress counters, restricted SSH negatives, tmux/recovery and cleanup PASS.
  Report `/tmp/opencode/dutkit-topology-q7qvenj2/report.json`.
  Debian base digest `8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0`.
  Topology image `sha256:4d96109c89c7255fa87f817ab7681c1d40be580ae2846e7236cdbf98c613abdc`.
  Static transport fixtures do not execute generated lifecycle plans. Active-job
  uncertainty/TTL and SSH credential revocation are not proven by this matrix.
- Publication scanner after its final fix: PASS, 317 history blobs / 167 historical
  paths / 208 working files, findings empty (counts grow after the integrated commit).
  A bounded pattern/path scan is not a full security audit or proof that arbitrary
  hidden secrets cannot exist. Repeat after final staging/commit before push.

## Real defects found during integration

- Exchange jobs could enter legacy read dispatch/completion: new guards reject
  them before mutation/callback. RED/GREEN checkpoints retained in Git history.
- Expiry after durable start could strand known-not-dispatched work Running:
  both post-claim and earlier domain-validation rejections now settle only safe,
  owned, unclaimed Running exchange jobs; uncertain/foreign/claimed work stays blocked.
- Managed recovery could race a live writer with only a pending marker:
  nonblocking directory-FD flock now serializes apply and recovery; both OS-lock
  regressions and full gate PASS. Uncooperative same-UID mutation is not prevented.
- Source snapshot failed on deleted tracked YAML and missed new TOML examples:
  regression RED 9451532, fix + 11 Docker Python tests GREEN. No gate was weakened.

## Remaining boundaries and next work

- Published as a74e929 to PUBLIC https://github.com/petrovichkr/dutkit with the
  required co-author trailer. HTTPS OAuth push lacked workflow scope; existing
  SSH key succeeded without modifying SSH configuration or forcing a push.
- GitHub Actions run 46803788123 PASS on native x86_64 and aarch64, including
  full gate, release build and actual-binary PoC smoke. No local ARM or
  VM/systemd/udev acceptance is inferred. Follow-up work is in handoff 0017.
- Full MVP/D/E/E2 acceptance remains open: physical adapters and timed UART
  collection; OS/service/package/binary execution; approved release trust and
  migration workflow; actual target VM/systemd/udev acceptance.
- Physical port, DTR/RTS, flash/reset/power need separate explicit host/device/
  operation approval. No such hardware or host configuration was changed.
- Future nonblocking decisions: release trust/migration policy and the scope of
  disposable VM/systemd acceptance, before introducing a host executor.

## Factual self-evaluation (1–5)

- Accuracy 5: exact commands, hashes and reports; mock and physical scope separated.
- Completeness 4: bounded software slices verified; full installer/trust/VM work remains.
- Clarity 4: quickstart and focused evidence docs exist; historical records retained.
- Actionability 5: runnable commands and explicit next acceptance boundaries.
- Conciseness 4: handoff retains audit evidence, final user report should stay short.
