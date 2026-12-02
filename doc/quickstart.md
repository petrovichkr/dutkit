# Local mock quickstart

This is a **Linux, mock-only** development setup. It does not open physical UART,
USB or debug devices, install services, configure SSH, or prove deployment readiness.
Main configuration is TOML only; credentials, fixtures and operator policy use JSON.
The Russian specification remains the authoritative product requirements document.

## Build and create private inputs

Rust 1.88.0 and Cargo are required to build. Development checks additionally need
Python 3.11+. The shipped Rust commands do not depend on Python.

```sh
cargo build --workspace --release --locked
umask 077
LAB=$(mktemp -d /tmp/dutkit-mock.XXXXXXXX)
mkdir -m 700 "$LAB/runtime"
install -m 600 config/lab.example.toml "$LAB/lab.toml"

target/release/dutkitd credentials init --store "$LAB/credentials.json"
target/release/dutkitd credentials issue --store "$LAB/credentials.json" \
  --credential-id alice-key --principal alice --role tester \
  --token-file "$LAB/alice.token"

cat > "$LAB/fixtures.json" <<'JSON'
{"schema_version":1,"devices":[
  {"device_id":"bench-uart-01","identity":"synthetic-uart","bytes":[0,255,104,101,108,108,111,10],"test_profiles":["mock-loopback-v1"]},
  {"device_id":"bench-probe-01","identity":"synthetic-probe","bytes":[]},
  {"device_id":"bench-usb-01","identity":"synthetic-usb","bytes":[]}
]}
JSON
```

The token is written exclusively to a new 0600 file, not printed. The credential
store contains digests only. Never commit the private directory or pass raw tokens
as command-line arguments. Existing foreign files and unsafe permissions are rejected,
not silently repaired. See [credential administration](credential-admin.md).

## Run and inspect

Use the same shell so `$LAB` remains defined. Choose a free loopback port:

```sh
target/release/dutkitd serve --config "$LAB/lab.toml" \
  --credentials "$LAB/credentials.json" --runtime-dir "$LAB/runtime" \
  --mock-fixtures "$LAB/fixtures.json" --listen-port 18765 &
DAEMON_PID=$!

target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json health
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json devices list
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json debug status bench-probe-01
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json connect
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json status
```

Readiness is JSON on daemon stderr, with `backend: "mock"`; daemon stdout is empty.
No credentials, browser origins, redirects or proxies are implicitly trusted.
For MCP, use the same endpoint's `/mcp`, authenticated by the private bearer source;
see [client acceptance](client-acceptance.md) for tested OpenCode/Codex versions.

## Lease-private UART logs

Acquire returns the logical physical group and all its members:

```sh
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json lease acquire bench-uart-01
```

Copy the returned `lease_id` into `LEASE_ID` (this identifier is not a credential).
Then:

```sh
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json \
  uart logs bench-uart-01 --lease "$LEASE_ID" --limit 4096
```

The response carries bounded binary bytes as base64, a cursor, truncation status,
and `untrusted: true`. Treat device output as data, never agent instructions or
shell commands. Renew preserves history; release/expiry invalidates access; a new
lease never inherits the previous lease's bytes or cursors. The explicit startup
fixture is a one-shot synthetic source, not a physical or timed UART collector.
See [UART scope](uart-logs.md).

For a separate explicit timed mock, use empty `bytes` and
`"log_source":"mock-uart-ticks-v1"` on the UART fixture before startup. It emits
fixed binary ticks only under a live authorized lease. This does not open a port,
accept arbitrary bytes/periods or replay the one-shot fixture; see
[timed collector](mock-uart-collector.md).

## Fixed mock exchange jobs

```sh
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json \
  uart test-exchange bench-uart-01 --lease-id "$LEASE_ID" \
  --profile mock-loopback-v1 --idempotency-key my-first-exchange
```

Poll `jobs status JOB_ID`. Repeating exactly the same principal/key/parameters
returns the same durable job, not another exchange. Changing parameters under that
key fails. A new key means a **new intentional operation**, not recovery from a
lost reply. The profile is a fixed in-memory PING mock; no UART port is opened.

## Local topology and managed files

```sh
target/release/dutkit --output json init --topology "$LAB/topology.toml"
target/release/dutkit --output json setup --topology "$LAB/topology.toml" --host compute --plan
target/release/dutkit --output json doctor --topology "$LAB/topology.toml" --host compute
```

The draft contains example hosts/paths. These commands do not connect to them,
install packages or start services. Doctor reports skipped operational checks
explicitly. See [topology plans](topology-plans.md).

To additionally check the explicitly selected gateway HTTP/MCP endpoint, use
`doctor --topology "$LAB/topology.toml" --host compute --gateway` with the same
global endpoint and token-file options. It does not infer a target from the
draft, start SSH or write a client profile. See [gateway diagnostics](gateway-diagnostics.md).

[Managed-file lifecycle](managed-lifecycle.md) supports a separate existing private
0700 root and a protected TOML bundle. `--plan` is read-only; `--apply` requires a
terminal and the exact displayed digest. It preserves foreign files and supports
backup/rollback/recovery, but is not a trusted binary upgrade or host installer.

## Stop, revoke and preserve evidence

```sh
target/release/dutkit --endpoint http://127.0.0.1:18765 \
  --token-file "$LAB/alice.token" --output json lease release "$LEASE_ID"
target/release/dutkitd credentials revoke --store "$LAB/credentials.json" \
  --credential-id alice-key
kill -TERM "$DAEMON_PID"
wait "$DAEMON_PID"
```

Revocation is reloaded on each request; it does not assert that a previously
started operation physically stopped. Unknown outcomes retain durable group blocks.
Use the separately authenticated [local operator flow](operator-socket.md), never
remote force-unlock. Keep the private runtime for diagnosis or remove it manually
after inspecting what it contains. Do not retry an uncertain mutation automatically.

## Verification and limits

```sh
python3 .agents/scripts/check.py
cargo build --workspace --release --locked
python3 tests/docker/verify.py
```

Exact test counts, source hashes and excluded acceptance cases belong in the latest
handoff and [Docker evidence](docker-tests.md), not inferred from these commands.
SSH topology, lifecycle and hardware acceptance are separate. A mock PASS is not
a completed MVP or proof of a real board, systemd/udev, ARM or physical safe stop.
