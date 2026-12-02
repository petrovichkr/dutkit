# Opt-in current-machine doctor

`dutkit doctor --topology <private.toml> --host <id> --local` checks the
**current machine** against the selected host plan. It does not connect to that
host. Without `--local`, doctor remains offline plan validation: no OS reads or
subprocesses. `--gateway` integration is a separate read-only gateway stage.

The local stage reads only `/usr/lib/os-release` (regular file, no final symlink,
root-owned non-writable-by-group/others ancestors and file, at most 16 KiB).
Only recognized Debian 13, unsupported or malformed classifications are emitted;
raw metadata is never returned. This deliberately stricter root-only ownership
policy skips nonstandard user-owned OS metadata.

Subprocesses have a cleared environment with only fixed PATH, LANG and LC_ALL,
null stdin, bounded concurrent stdout/stderr reads (64 KiB per pipe plus one
overflow detection byte), kill-on-drop, a one-second command timeout and a shared
five-second stage deadline including the bounded OS metadata read. A blocking
regular-file read runs off the async executor; timing out does not cancel kernel
I/O already in progress, but no subsequent probe starts. There is no shell or PATH lookup:

- `/usr/bin/ssh -V`
- `/usr/bin/systemctl --version`
- `/usr/bin/dpkg-query -W -f=${db:Status-Status}\\n PACKAGE`, only for the plan's
  static allowlist: openssh-client, openssh-server, tmux, systemd.
- `/usr/bin/systemctl is-active -- UNIT`, only generated `dutkit-*.service`
  filenames independently derived from typed noninteractive SSH steps and matched
  against the plan's generated filenames. Unit file contents are never executed.

Probe errors and states produce static descriptions, roles and hints, never raw
stderr/stdout or arbitrary version text. Active units do not prove transport
health. Inactive units warn; failed units fail; unavailable managers skip. The
JSON envelope indicates successful diagnostic collection, not all checks passing;
`operational_health_verified` remains false. No packages are installed, services
started/restarted, journal queried, SSH sessions opened or devices accessed.

## TDD evidence

Derived requirement: explicit read-only local diagnostics with offline default,
strict executable/argument scope, secret-safe results and bounded execution.

- RED: `cargo test -p dutkit --test local_doctor --locked` failed with missing
  `DoctorArgs.local` and `lifecycle_cli::local_doctor` (commit `5ad9a7c`).
- GREEN: `cargo test -p dutkit --test local_doctor --test lifecycle_plans --locked`
  passed ten local-doctor tests and thirteen lifecycle-plan tests;
  `cargo clippy -p dutkit --all-targets --locked -- -D warnings` passed.
- An initial `python3 .agents/scripts/check.py` passed the full workspace gate.
  The final rerun passed documentation checks but stopped at concurrent,
  parent-owned formatting changes in network.rs and product_gateway.rs; the
  integrator must rerun the full gate on the combined final tree.
- Fake probes cover OS/packages/versions, stopped/failed units, unavailable probes,
  injected unsupported package/file contents, static redaction and total budget.
- Private owned Python fixtures exercise actual pipe-reader timeout, output
  overflow, exit status, spawn failure and cleared environment. They do not invoke
  host services. Exact allowlisted argv are checked separately without execution.

Coverage percentage was not measured. Actual Debian guest CLI acceptance and
systemd-manager/package behavior remain separate tests; these unit results are
not a claim of VM, installer, SSH transport or hardware acceptance.
