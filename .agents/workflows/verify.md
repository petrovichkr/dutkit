# Verification workflow

## Always

Inspect the final diff and run `python3 .agents/scripts/check.py`. For a strictly
documentation-only edit, `--docs-only` is sufficient; report that scope explicitly.
The gate exits nonzero for failed checks and labels missing-workspace Rust checks
as skipped. It never turns a failed Cargo invocation into a documentation pass.

## Once the workspace exists

The default gate runs, in order:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The toolchain file must pin a concrete stable version and include rustfmt/clippy.
Add the Rust CI build matrix when creating the workspace; the bootstrap CI is a
single Ubuntu runner, not proof of x86_64/aarch64 support.

## Extra checks by change

| Change | Additional evidence |
|---|---|
| Lease/jobs/recovery | Concurrent clients, fake-clock expiry, restart, failed cleanup, cancellation |
| HTTP/CLI/MCP | End-to-end authorized/unauthorized calls, equivalent errors, stdout/stderr and exit status |
| UART | PTY binary/UTF-8, bounds, cursor loss/truncation, unplug simulation, timeout |
| Configuration/lifecycle | Temporary filesystem or disposable VM; idempotency, external edits, rollback |
| Release/build/dependencies | `cargo build --workspace --release --locked`; target architecture builds |
| Hardware/SSH deployment | Separately approved host/operation and actual environment/client versions |

A hardware or client test that was not run is **not verified**. Record why it
was skipped. Do not install services or modify the developer host to manufacture
a passing integration test.

For a failed check, record the command and cause, fix the cause, then rerun the
affected check and gate when appropriate. Do not repeat unchanged failed commands
or disable a check to claim completion.
