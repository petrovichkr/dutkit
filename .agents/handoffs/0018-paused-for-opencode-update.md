# Paused for OpenCode update and session restart

Status: work resumed at the owner's explicit request
Date: 2026-12-02
Pause checkpoint: 563c7a3
Published baseline at the pause: a74e929

## Verified after resumption

- NAT-01 engineer jump outage passed
  (`/tmp/opencode/dutkit-vm-9qzz5b2k/report.json`). Bastion closed only
  the new peer port from the shared gateway/workstation NAT address.
  The gateway socket and both reverse listeners survived; compute still
  reached 11 MCP tools. A new tmux client reached the original pane PID
  and marker. Native Rust 506, Python 157; three-guest cleanup passed.
- NAT-01 gateway tunnel outage passed
  (`/tmp/opencode/dutkit-vm-k3uzf6_p/report.json`). The same engineer SSH
  shell got 11 MCP tools, exit 5 with the gateway SSH unit stopped, and
  11 tools after starting it. The MCP reverse listener disappeared and
  returned; the engineer reverse listener and mock daemon PID stayed
  stable. Native Rust 506, Python 157; three-guest cleanup passed.
- NAT-01 tunnel authentication passed
  (`/tmp/opencode/dutkit-vm-8c75i02w/report.json`). HTTP health and MCP
  initialize returned 401/401/200 over the generated forwards for missing,
  invalid and valid tokens. Neither denial created an MCP session;
  authenticated `lab_health` returned backend `mock`. Native Rust 506,
  Python 157; three-guest cleanup passed.
- NAT-01 MCP lease recovery after daemon restart passed
  (`/tmp/opencode/dutkit-vm-ww169xpf/report.json`). Restarting the mock daemon
  kept the SQLite inode, both SSH transport PIDs and both bastion reverse
  listeners. A new MCP session rejected the old lease before its 120-second
  TTL and acquired and released a new lease for the same group. Native
  Rust 506, Python 157; three-guest cleanup passed.
- NAT-01 MCP lease contention and TTL passed
  (`/tmp/opencode/dutkit-vm-6t7x9jr5/report.json`). Two independent MCP
  sessions over the fixture-installed SSH forwards returned `BUSY`
  before the 15-second TTL and `LEASE_EXPIRED` on renewal afterward.
  The second tester acquired and released a new lease for the same group.
  The first run exposed NAT-03-only guest dispatch for the two lease phases;
  enabling them for NAT-01 fixed the run. Native Rust 506, Python 157;
  three-guest cleanup passed.
- LAN-01 unapproved local forwarding denial passed
  (`/tmp/opencode/dutkit-vm-p66e8y6r/report.json`). Gateway allowed only
  `PermitOpen 127.0.0.1:18765` for the machine account. The temporary
  `ssh -L` listener opened locally, but the gateway rejected the channel
  to its loopback SSH port. The installed transport kept its PID; compute
  and the engineer reached 11 MCP tools afterward. Native Rust 506,
  Python 157; three-guest cleanup passed.
- LAN-01 engineer key revocation passed
  (`/tmp/opencode/dutkit-vm-y_sc17qt/report.json`). New logins were denied
  both before and after the targeted TCP disconnect. The original tmux
  client and pane stayed attached until that disconnect. Restoring the key
  let a new client reach the same pane PID and marker. Compute kept 11 MCP
  tools during the outage; the engineer reached 11 after recovery. Native
  Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 compute machine key revocation passed
  (`/tmp/opencode/dutkit-vm-_hh6_wvm/report.json`). A fresh connection got
  public-key denial while the installed tunnel still exposed 11 MCP tools.
  Closing that socket caused the unit's retry to fail and MCP connect to
  exit 5. Restoring the original key and restarting the unchanged unit
  restored 11 tools; the mock daemon kept its PID. Native Rust 506,
  Python 157; three-guest cleanup passed.
- LAN-01 MCP lease recovery after daemon restart passed
  (`/tmp/opencode/dutkit-vm-dfw0dxvn/report.json`). Restarting the mock
  daemon during an active lease kept the SQLite inode and installed SSH PID.
  A new MCP session rejected the old lease before its 120-second TTL and
  acquired/released a new lease for the same group. Native Rust 506,
  Python 157; three-guest cleanup passed.
- LAN-01 MCP lease contention and TTL passed (`/tmp/opencode/dutkit-vm-2bsvr9fm/report.json`).
  Two principals used separate MCP sessions over the product-installed tunnel.
  The second acquire got `BUSY`; after the original lease's 15-second TTL,
  renewal got `LEASE_EXPIRED` and the second principal acquired and released
  a different lease ID for the same group. Native Rust 506, Python 157;
  three-guest cleanup passed.
- LAN-01 TUN-forwarding policy passed (`/tmp/opencode/dutkit-vm-_0i3u8hl/report.json`).
  Gateway enforced `PermitTunnel no`. The client opened a guest-only TUN,
  got an explicit server rejection and exited 255. No test TUN existed
  on gateway. The installed transport kept its PID; compute and the engineer
  session got 11 MCP tools afterward. Native Rust 506, Python 157;
  three-guest cleanup passed.
- LAN-01 X11-forwarding policy passed (`/tmp/opencode/dutkit-vm-1rpojgys/report.json`).
  Gateway's machine account had effective `X11Forwarding no` and
  `MaxSessions 0`. The forced attempt exited 255 at session channel open;
  no connection reached the guest display. The installed transport kept its
  PID; compute and the engineer session got 11 MCP tools afterward. Native
  Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 agent-forwarding policy passed (`/tmp/opencode/dutkit-vm-ka139_ov/report.json`).
  Gateway enforced `AllowAgentForwarding no` and `MaxSessions 0` for compute's
  machine account. Explicitly selecting a running guest agent still resulted
  in exit 255 at session channel open. The installed transport kept its PID;
  compute and the engineer session got 11 MCP tools afterward. Native
  Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 PTY policy passed (`/tmp/opencode/dutkit-vm-j7pu8qkb/report.json`).
  Gateway's machine account had effective `PermitTTY no` and
  `MaxSessions 0`; forced PTY closed with exit 255 at session channel open.
  The engineer got a real devpts terminal on compute and reached 11 MCP tools
  and one inventory item in that session. Native Rust 506, Python 157;
  three-guest cleanup passed.
- LAN-01 SFTP policy passed (`/tmp/opencode/dutkit-vm-7f7ncn9m/report.json`).
  Gateway had a configured SFTP subsystem and effective `MaxSessions 0`
  for compute's machine account. The real subsystem attempt was refused
  at channel open with exit 255. The installed transport kept its PID;
  compute and the engineer session got 11 MCP tools afterward. Native
  Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 transport outage passed (`/tmp/opencode/dutkit-vm-k_93qp_b/report.json`).
  The same engineer SSH shell got 11 MCP tools, then exit 5 with the
  product-installed compute unit stopped, then 11 tools after starting it.
  The loopback forward disappeared and returned; the mock gateway stayed
  healthy with the same PID. Native Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 engineer outage passed (`/tmp/opencode/dutkit-vm-dggncv1s/report.json`).
  Closing the sole workstation-to-compute TCP connection left the
  product-installed transport PID unchanged and 11 MCP tools reachable on
  compute. A new SSH/tmux client reached the original pane PID and marker.
  Native Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 tunnel authentication passed (`/tmp/opencode/dutkit-vm-lkiacooq/report.json`).
  HTTP health and MCP initialize both returned 401 for missing and invalid
  tokens and 200 for a valid token through the product-installed local forward.
  Rejected requests created no MCP sessions. Authenticated `lab_health`
  returned mock, and workstation still got 11 tools. Native Rust 506,
  Python 157; three-guest cleanup passed.
- LAN-01 local port conflict passed (`/tmp/opencode/dutkit-vm-kw0d0cox/report.json`).
  The product-installed unit's SSH process exited 255 on occupied
  127.0.0.1:28765. The same fixture listener PID kept returning the marker.
  Releasing the port restored 11 MCP tools on compute and workstation;
  unit, ownership manifest and gateway PID stayed unchanged.
  Native Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 rejected an unauthorized compute client key
  (`/tmp/opencode/dutkit-vm-xyi91i1p/report.json`). The product-installed unit
  got public-key denial and exit 255, opened no forward, and connect exited 5.
  The original identity restored 11 MCP tools on compute and workstation;
  unit, ownership manifest, host pin and gateway PID stayed unchanged.
  Native Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 gateway host key mismatch passed (`/tmp/opencode/dutkit-vm-sorsux9y/report.json`).
  The product-installed compute unit rejected a different valid key pinned
  for gateway; no local forward opened and connect exited 5. The original
  pin restored 11 MCP tools on both compute and workstation. Unit and
  ownership manifest bytes and the gateway PID stayed unchanged.
  Native Rust 506, Python 157; three-guest cleanup passed.
- LAN-01 reverse forwarding policy passed (`/tmp/opencode/dutkit-vm-61ck2vwm/report.json`).
  Generated gateway policy allowed only the local forward and rejected a
  reverse request from the compute account with exit 255. No reverse listener
  appeared. The product-installed compute service kept its PID; compute and
  the engineer session got 11 MCP tools through it. Native Rust 506,
  Python 157; three-guest cleanup passed.
- NAT-03 tunnel authentication passed (`/tmp/opencode/dutkit-vm-_nqpth_b/report.json`).
  HTTP health and MCP initialize both returned 401 for missing and invalid
  tokens and 200 for a valid token through the generated tunnel; rejected
  requests created no MCP sessions. Authenticated `lab_health` returned mock.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 MCP lease recovery after daemon restart passed
  (`/tmp/opencode/dutkit-vm-nef7a3x9/report.json`). Restarting the mock
  daemon with an active lease kept the SQLite inode and both SSH transport
  PIDs. A new MCP session rejected the old lease before its 120-second TTL
  and acquired/released a new lease for the same group. Native Rust 506,
  Python 157; four-guest cleanup passed.
- NAT-03 MCP lease contention and TTL passed (`/tmp/opencode/dutkit-vm-hdwm6280/report.json`).
  Two principals used separate MCP sessions through the generated tunnel.
  The second acquire got `BUSY`; after the first lease's 15-second TTL,
  renewal got `LEASE_EXPIRED` and the second principal acquired and released
  a different lease ID for the same group. Native Rust 506, Python 157;
  four-guest cleanup passed.
- NAT-03 TUN-forwarding policy passed (`/tmp/opencode/dutkit-vm-woa81ra7/report.json`).
  All three forwarding accounts had effective `PermitTunnel no`; clients
  opened guest-only TUN interfaces and got explicit server rejections
  and exit 255. No test TUN existed on bastion. The engineer jump still
  reached 11 MCP tools and one inventory item. Native Rust 506, Python
  157; four-guest cleanup passed.
- NAT-03 X11-forwarding policy passed (`/tmp/opencode/dutkit-vm-jinx9n8o/report.json`).
  All three forwarding accounts had effective `X11Forwarding no` and
  `MaxSessions 0`. The forced X11 attempts exited 255 at session channel
  open; no guest display listener received a connection. The generated
  engineer jump still reached 11 MCP tools and one inventory item.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 agent-forwarding policy passed (`/tmp/opencode/dutkit-vm-igzkinbu/report.json`).
  All three bastion forwarding accounts had effective `AllowAgentForwarding no`
  and `MaxSessions 0`. Attempts with a live guest-only agent explicitly
  selected in SSH exited 255 at session channel open. The engineer jump still
  reached 11 MCP tools and one inventory item. Native Rust 506, Python 157;
  four-guest cleanup passed.
- NAT-03 PTY policy passed (`/tmp/opencode/dutkit-vm-im669iq0/report.json`).
  All three bastion forwarding accounts had effective `PermitTTY no` and
  `MaxSessions 0`; forced PTY attempts exited 255 at session channel open.
  The engineer obtained a real devpts terminal on compute and got 11 MCP
  tools and one inventory item in that session. Native Rust 506, Python
  157; four-guest cleanup passed.
- NAT-03 engineer key revocation on compute passed
  (`/tmp/opencode/dutkit-vm-1paax2sn/report.json`). Fresh logins reached compute
  via bastion and failed public-key authentication; the existing shell still
  got 11 MCP tools. Closing its loopback SSH socket left both reverse
  listeners and compute MCP active. Restoring authorization recovered the
  engineer login. Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 workstation jump key revocation passed
  (`/tmp/opencode/dutkit-vm-_bdx33ix/report.json`). Fresh jump authentication
  failed while the same shell still got 11 MCP tools. Closing the workstation
  connection left both reverse listeners up and 11 tools reachable on compute.
  Restoring authorization recovered the generated engineer jump. Python 157;
  Rust 506 on full rerun after an `AlreadyOwned` operator test failure that
  passed in isolation. Four-guest cleanup passed.
- NAT-03 gateway key revocation passed (`/tmp/opencode/dutkit-vm-9fon2bgt/report.json`).
  Fresh authentication failed while the live gateway tunnel still served
  11 tools. Closing the gateway connection denied automatic retries and
  made connect exit 5 without interrupting engineer SSH. Restoring the key
  recovered 11 tools in the same shell; the mock daemon PID stayed unchanged.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 compute key revocation passed (`/tmp/opencode/dutkit-vm-8_1rnxr_/report.json`).
  Removing compute's key denied fresh authentication while the existing
  tunnel still carried 11 MCP tools. Closing that one TCP connection
  caused denied unit retries and exit 5 on connect; gateway reverse MCP
  stayed up. Restoring authorization recovered 11 tools and engineer SSH.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 bastion forwarding policy passed (`/tmp/opencode/dutkit-vm-rhbw3sy4/report.json`).
  All three generated forwarding accounts denied SFTP, direct TCP to the
  unapproved bastion SSH endpoint, and an unapproved reverse listener
  (nine exits 255). Both approved listeners stayed on loopback; the
  engineer jump still reached 11 MCP tools and one inventory item.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 rejected an unauthorized compute client key
  (`/tmp/opencode/dutkit-vm-x1wwoq1c/report.json`). OpenSSH exited 255 with
  public-key authentication denied, no forward listener opened, and CLI
  connect exited 5. Restoring the original identity recovered 11 MCP tools;
  the generated unit, bastion authorization and server host pin were unchanged.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 compute port conflict passed (`/tmp/opencode/dutkit-vm-hq4karjz/report.json`).
  A separate guest process occupied 127.0.0.1:28765. Generated SSH exited 255
  with address-in-use, and the same listener PID kept serving the marker.
  After the port was released, the unchanged unit restored 11 MCP tools.
  Native Rust 506, Python 157; four-guest cleanup passed.
- NAT-03 bastion host key mismatch passed
  (`/tmp/opencode/dutkit-vm-se9fdnqx/report.json`). A different valid key
  pinned in compute's known_hosts caused the generated unit to reject the
  bastion host key, open no local forward, and leave the pin unchanged.
  CLI connect exited 5 and returned 11 MCP tools after the original pin
  was restored. Generated unit bytes were unchanged. Native Rust 506,
  Python 157; four-guest cleanup passed.
- NAT-03 engineer jump outage passed (`/tmp/opencode/dutkit-vm-uc15nckt/report.json`).
  Exactly one workstation-to-bastion TCP connection was closed; both reverse
  listeners stayed up, and compute got 11 MCP tools while tmux was detached.
  A new SSH/tmux client attached to the original pane with the same PID and
  saved marker. tmux 3.5a was installed offline by the fixture. The separate
  `--engineer-outage` mode did not repeat the gateway failure. Native Rust
  506, Python 157; four-guest cleanup passed.
- NAT-03 gateway tunnel outage and recovery passed
  (`/tmp/opencode/dutkit-vm-frb2vw03/report.json`). The same engineer SSH
  connection and remote shell got 11 MCP tools, then exit 5 with the
  generated gateway unit stopped, then 11 tools after restart. Bastion
  reverse SSH and the mock daemon PID stayed unchanged. Native Rust 506,
  Python 157; four-guest cleanup passed.
- Generated COLOC-03 passed in three Debian 13 guests
  (`/tmp/opencode/dutkit-vm-pjnm873n/report.json`). One exact compute unit,
  two bastion policies, one gateway process on bastion+gateway, and public
  TCP port 22 only. The engineer jump returned 11 MCP tools and one inventory
  item; machine exec was denied. Through the allowed tunnel both invalid and
  missing tokens got 401 and the observer could not acquire. The fixture
  stopped the guest-only resolver and installed the files; product apply
  and full §2.4 fault coverage remain separate. Cleanup passed.
- Generated COLOC-02 passed in one Debian 13 guest
  (`/tmp/opencode/dutkit-vm-4kdf4qve/report.json`). The all-local plan contained
  no SSH steps or files. The fixture started the mock gateway on the planned
  loopback endpoint. CLI got 11 MCP tools and one inventory item; missing and
  invalid tokens got MCP HTTP 401. Observer acquire, competing tester acquire,
  foreign release, owner renewal and release, and actual 15-second expiry
  behaved as expected. Native Rust 506, Python 157; cleanup passed.
  Generated COLOC-03 remains.
- Generated COLOC-01 passed in three Debian 13 guests
  (`/tmp/opencode/dutkit-vm-mzgn9ec3/report.json`). The fixture installed one
  exact reverse-SSH unit and two bastion policies. Co-located compute+gateway
  got 11 local MCP tools before and after the unit stopped; the generated jump
  from a separate workstation got 11 tools and one inventory item in the SSH
  session. Both machine exec attempts were denied. Native Rust 506, Python
  157; cleanup passed. Generated COLOC-02/03 remain.
- Generated NAT-03 passed in four separate Debian 13 guests
  (`/tmp/opencode/dutkit-vm-4u564tns/report.json`). Two exact generated units
  and three bastion SSH policies; the independent workstation reached compute
  via the generated jump and got 11 MCP tools and one inventory item in that
  SSH session. Three independent NATs dropped direct ingress; all three
  forwarding accounts denied exec. The fixture installed the files. Four
  guests required a 5 GiB container limit; isolation and cleanup passed.
  Native Rust 506, Python 156. Generated COLOC is the next matrix slice.
- Generated NAT-02 passed in three Debian 13 guests
  (`/tmp/opencode/dutkit-vm-pf25omvc/report.json`): local workstation+compute
  reached the mock gateway through the two installed generated units, getting
  11 MCP tools and one inventory item. No reverse SSH on bastion, both
  machine exec attempts denied, both independent NATs blocked direct ingress.
  Fixture installed the artifacts. Cleanup passed; native Rust 506, Python 155.
- Generated NAT-01 passed in three Debian 13 guests
  (`/tmp/opencode/dutkit-vm-2t7x7ier/report.json`): two separate routed NATs,
  measured ingress drops and translated SSH peers, two exact generated units
  and three generated SSH fragments. Generated engineer jump reached compute,
  whose CLI returned 11 MCP tools and one inventory item. All three bastion
  forwarding accounts rejected machine exec. Fixture installation, not NAT
  product apply. Cleanup passed; native Rust executions 506, Python 154.
- Three independent Debian 13 guests passed LAN-01
  (`/tmp/opencode/dutkit-vm-w07ltrop/report.json`). Workstation used the
  generated engineer SSH argv; compute observed `192.0.2.30 -> 192.0.2.20:22`.
  CLI in the SSH session got 11 MCP tools and one inventory item through
  the product-installed compute tunnel. After a stop and no-op reapply,
  LAN SSH still worked but MCP connect exited 5. All QEMU and container
  cleanup passed; native gate 506, Python suites 153. Gateway remains a fixture.
- Two independent Debian 13 guests passed the LAN-01 compute-to-gateway leg
  with actual product setup (`/tmp/opencode/dutkit-vm-jj7tfadq/report.json`).
  Verified byte-exact installed unit, inter-guest SSH, CLI/MCP, machine exec
  channel rejection, workstation engineer SSH from the tools container and
  manual-stop preservation on reapply. Gateway policy was generated and
  installed by the fixture; no product gateway apply or third LAN guest.
  Both QEMU processes stopped and the container was removed. Native gate:
  506 Rust test executions; offline Python suites: 153.
- Managed-file and compute OS lifecycle locks now release on normal drop,
  even while a duplicate of their directory descriptor remains open. Both
  focused tests reproduced spurious `NeedsRecovery` before the fix. The
  parallel core stress check also exposed a pre-existing privacy-test false
  positive: UID digits in a hex digest. The test validates digest syntax
  separately; 100 parallel runs of 42 core tests passed after both fixes.
- Owner approved the private Debian 13 mock binary switch and rollback without
  migration ([ADR 0013](../../doc/adr/0013-private-mock-release-switch.md)).
  `/tmp/opencode/dutkit-vm-cdqcnzjn/report.json` passed signed upgrade,
  explicit activation, rollback after new jobs, unchanged SQLite during
  switch, maintenance races, rejected invalid signed inputs and actual CLI
  kills during partial staging and on either side of the pointer switch.
  The fixture seeded the installation and made offline backups; production
  install, key policy and DB migration/restore are outside this result.
  Native fmt/Clippy and 504 Rust test executions passed with `RUST_TEST_THREADS=1`
  (`/tmp/opencode/dutkit-upgrade-native-serial.log`); normal parallel attempts
  hit intermittent existing OS setup tests. Python suites: 152; offline
  OpenSSL review: 31 checks (`/tmp/opencode/dutkit-releases-a405keh7/report.json`).
  Isolated Docker gate also passed 504 Rust executions, snapshot
  `e5d2b2955332be0b6d64368593e751a5b6e2760080d230a6a1c698d53d72a413`.
- Owner approved narrow compute LAN uninstall and forward recovery
  ([ADR 0012](../../doc/adr/0012-compute-lan-os-uninstall.md)). Product
  uninstall passed `--require-os-uninstall` in disposable Debian 13,
  `/tmp/opencode/dutkit-vm-x7xed5wl/report.json`. A byte-identical inode
  replacement after the prompt was rejected and preserved. Five actual CLI kills
  covered stop intent, unlink, reload acknowledgement, retirement and
  ambiguous reload intent. A pending journal blocks normal setup/uninstall;
  ambiguous reload stays blocked for manual reconciliation. The working host
  was not modified. Native gate: 504 Rust executions on the final rerun;
  existing private-file recovery test earlier failed once and passed alone
  and on rerun. Python suites: 152, release mock smoke also passed.
- Local `uninstall --plan` for the one compute-only LAN unit passed disposable
  Debian 13 VM acceptance, `/tmp/opencode/dutkit-vm-tdmle635/report.json`: owned
  active and inactive unit recognized, identical foreign unit rejected, files
  and services unchanged, cleanup passed. Output is review only. The native
  gate passed with 502 Rust test executions on rerun; an existing private-file
  recovery test returned `NeedsRecovery` on the first run and passed in
  isolation and on the full rerun.
- Published setup baseline `58af308`: GitHub CI run `46914746836` passed on
  native x86_64 and aarch64.
- Product compute-only LAN setup implemented in `c987463`, plus the workspace
  lockfile refresh. `--require-os-setup` VM acceptance passed on Debian 13,
  `/tmp/opencode/dutkit-vm-ur494nm4/report.json`, cleanup passed. The VM exercised
  exact TTY approval, rejected a foreign identical unit, installed without
  starting or enabling, forwarded MCP after explicit start, and preserved a
  manual stop on reapply. This is one unit in a same-guest logical LAN; no
  product package, user, sshd, binary or DB installation.
- Native gate: fmt, Clippy and 498 Rust test executions passed; log
  `/tmp/opencode/dutkit-os-setup-native-gate.log`. Python suites: 7+17+13+44+53+18.
  Release smoke and signed candidate review reports:
  `/tmp/opencode/dutkit-poc-qwm9w9wu/report.json` and
  `/tmp/opencode/dutkit-releases-ot5tc9rs/report.json`.
- Before the OS-setup changes, isolated Docker commit `4757391` passed 460 Rust
  executions and all seven transport scenarios passed with OpenCode 2.4.3 and
  Codex 0.172.0. See the Docker and topology evidence docs for exact hashes.
- Further OS apply profiles, interrupted OS setup recovery, general production
  release installation/migration policy and hardware remain separate decisions.

## Resume instructions

The owner paused to update OpenCode, then explicitly resumed work. Continue the
hardware-free roadmap under the approvals below.
Inspect `git status --short` first. Preserve all modified/untracked work.

At the pause all delegated agents had returned. The OS-setup agent was told to stop and
confirmed: **no files changed, no implementation/tests/probes/commits/pushes, no
  active background jobs**. The previously running VM has completed successfully.

On resumption product implementation and disposable-VM test preparation were
assigned separately. The existing offline suites passed: gate scripts 7,
clients 17, Docker 13, topology 44, VM 41, release 18.

Read handoff 0017 for earlier context, but its active-work and proposal statuses
are historical: this file supersedes them. Handoff 0016 describes the published
baseline and native x86_64/aarch64 CI, not the current unpublished follow-up.

## Newly approved owner decisions

1. **Offline Ed25519:** signed local bundle verification and review-only
   `dutkit upgrade --plan --bundle-dir ... --trusted-key-file ...`. Explicit local
   public-key pin outside bundle; schema 3 only; no install, artifact execution,
   runtime DB inspection/migration/restore, key generation/rotation or downloader.
   ADR 0010 is only partially accepted; its remaining migration/apply policies
   must not be silently marked accepted.
2. **Component logs:** first local transport-only slice, units from the explicit
   protected topology plan, OS journal permissions without sudo, bounded metadata
   and classified systemd events, **no raw MESSAGE**. Gateway/hardware remain
   unsupported; no guessed unit names or implicit service actions.
3. **First OS apply contract, approved and since verified in VM:**
   `setup --apply [--start]`, exactly compute-only LAN/one generated SSH unit;
   fixed `/etc/systemd/system` and private `/var/lib/dutkit-os-setup`; existing
   verified nonroot account/dependencies/keys; local root plus exact TTY-digest
   approval. No enable-on-boot, package/account/sshd/binary/DB changes. Uncertain
   service commands leave recovery-required journal and block replay. Default
   `--plan` stays offline; OS preview requires explicit `--plan --local`.
   **Actual apply acceptance only in the disposable Debian VM, never the developer
   host.** Initial approval interaction aborted; a repeated interaction explicitly
   selected “Да, узкий compute apply”. The owner then asked what the question was;
   it was explained, without expanding authority, and work was subsequently paused.

No physical devices, DTR/RTS, flash/reset/power or developer-host service/SSH/
firewall changes were authorized. Do not confuse VM fixture installation with
product setup. The narrow product OS executor was completed after the pause.

## Latest verified software

- Parent integrated gate: **460 Rust test executions PASS**, fmt and workspace
  all-target Clippy `-D warnings`; log
  `/tmp/opencode/dutkit-component-logs-native-gate.log`.
- Locked release build PASS. Current files:
  - dutkit `bea29309fd98c8db0d5837f0f7704f2b257ea88e29c321cb2ef50e9759b13711`
  - dutkitd `7f16cf740db0688528d1b5abe32501bbad1869a41bd9b9cea8b3cc0ce651f69b`
- Actual Debian 13 TCG VM **PASS**, phase complete:
  `/tmp/opencode/dutkit-vm-6ctu7r11/report.json`. Includes manual gateway lifecycle,
  byte-exact CLI-generated SSH transport unit execution, CLI/MCP, local/combined
  doctor, metadata-only component logs, stopped-service invariance and unprivileged
  journal access without changing groups. Cleanup/unchanged isolation PASS.
  This is same-guest logical LAN and manual installation, NOT a product installer.
- VM offline guards: **41 PASS** before the latest actual run. VM guest/log hook
  changes remain uncommitted in `tests/vm/guest.py` and `test_guards.py`.
- Core signed-release verifier GREEN d92d2a5: 14 integration and 3 private release
  tests; full core suite 170 PASS at that checkpoint. CLI adds 4 actual-process
  release-plan tests. Explicit current-UID protected inputs, domain-separated
  strict Ed25519, streaming hashes, ELF64 target checks and mutation guards.
- Independent OpenSSL + actual CLI signed-candidate acceptance **PASS**:
  `/tmp/opencode/dutkit-releases-uc4910fd/report.json`, repeated positive review
  and **29 negative cases**, 18 Python guards; GREEN 54bd05a. Ephemeral TEST KEY,
  not an official release/production trust root. Inputs were CLI 8a8b0958… / daemon
  7f16cf74… (before component logs), not the latest CLI above. Cargo binaries had
  nlink 2; explicit single-link copies in
  `/tmp/opencode/dutkit-release-inputs-759pkk8g/` preserved identical hashes rather
  than weakening hardlink rejection. Earlier i9a4t0oo attempt failed preflight.
- Component logs GREEN 563c7a3: 8 unit/owned-fixture + 4 actual CLI tests and
  focused Clippy PASS. No developer-host journals/services probed.
- Managed process-crash recovery GREEN 8be2a27: six real child exits around actual
  apply/recovery boundaries, explicit approval, OS-lock release, original backup
  and foreign preservation. No production crash hook; not a power-loss proof.
- Canonical deadline fix a7e83dd: real authenticated middleware GET/HEAD 504
  TIMEOUT versus POST/DELETE 503 OUTCOME_UNKNOWN. CLI input-rejection fix ad74e9f
  accepts documented 405/413 INVALID_ARGUMENT only, other mismatches remain invalid.
- Latest seven-case transport rerun before signed-review dependencies: **7 PASS**,
  14 real OpenCode/Codex completions and cleanup:
  `/tmp/opencode/dutkit-topology-2es48jpm/report.json` (CLI 1d433fa6… / daemon9b1e299e…).
- Real native-profile timed MCP clients PASS:
  `/tmp/opencode/dutkit-clients-opu304i5/report.json`; growing bounded UART history
  and successor cursor rejection; 17 Python client guards. These hashes precede
  the last signed-review/log additions; do not attribute them to newer binaries.

## Historical state at the pause

- `release_cli.rs`, parent main/network wiring, CLI fixture dev-dependencies/tests,
  workflow/snapshot guards, VM logs hook, docs and handoff updates are uncommitted.
  Existing local GREEN/RED commits after a74e929 have not been pushed.
- Docker source gate last completed for **422** tests, not the latest 460:
  snapshot `ce50f242b7590b06cc72b92e45191550bcdef70232cd3322d9052497c6b0acf6`,
  image `sha256:bf11427e37837d8ea3de6241195541334cb9776f3bcb79a9fc852ba86799b059`.
  Re-run against the final integrated tree. Latest Python Docker source guards:
  13 PASS, release harness Python only; no private keys/pins/signatures/runtime.
- New immutable CI refs and VM/release offline guard discovery are wired locally,
  but not yet verified by a new GitHub run. Native baseline CI run 46803788123 PASS
  does not prove this later tree. Cargo audit is **not installed**; no audit PASS
  claimed and no host tool installation performed.
- The optional signed-review payload/acceptance INSIDE the VM is NOT implemented.
  Its public test candidate/pin were inspected but not copied. Do not claim it ran.
- Before publication: integrate accurate latest docs/handoffs, run full gate and
  Python suites, relevant final binary acceptance, secret/runtime scan of working
  tree/staging/history, review diff, commit with required co-author and push without
  force via existing SSH. Await both native CI jobs. Do not publish unfinished WIP
  as verified merely because the owner paused for an app update.
- On resumption implement the explicitly approved narrow OS-setup profile as a
  new bounded slice; read prior contract above. No OS-setup source file exists yet.

## Publication and storage notes

Required final trailer: `Co-authored-by: GPT-6.1 Sol (OpenAI) <noreply@openai.com>`.
Repo: existing PUBLIC https://github.com/petrovichkr/dutkit; no force push/new repo.
HTTPS token lacks workflow scope; use command-local existing SSH options from 0017.
Old task runtime archives were moved intact to
`/var/tmp/dutkit-acceptance-archive-w814hlzs/`, with original /tmp paths preserved
as symlinks after tmpfs filled. No evidence data or foreign Docker resources deleted.
