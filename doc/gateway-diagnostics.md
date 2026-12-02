# Read-only gateway diagnostics

`dutkit connect`, `dutkit status` and explicit `doctor --gateway` continue the
software part of stage E. They use the existing protected bearer source and the
explicit global `--endpoint` (loopback only), not addresses inferred from topology.
They do not start SSH, services, devices or an agent, acquire leases, invoke tools,
write MCP client profiles, or modify host/client configuration.

```sh
dutkit --endpoint http://127.0.0.1:18765 --token-file /private/alice.token --output json connect
dutkit --endpoint http://127.0.0.1:18765 --token-file /private/alice.token --output json status
dutkit --endpoint http://127.0.0.1:18765 --token-file /private/alice.token --output json \
  doctor --topology /private/topology.toml --host compute --gateway
```

## Checks and boundaries

- `connect` first reads authorized HTTP health, then performs an actual official
  rmcp initialize and bounded tools catalog query at `/mcp`. A healthy HTTP route
  alone is insufficient. Compatibility here requires the basic DutKit catalog
  (`lab_health`, `lab_list_devices`); it is not acceptance of an arbitrary model,
   client profile, tool execution, host services or real hardware.
- Successful `connect` also returns native OpenCode V2 JSON and Codex TOML
  **profile proposals**, not writes. They refer to `DUTKIT_MCP_BEARER`, contain no
  bearer value and do not grant blanket tool permissions. Supply that variable
  only to the intended client process from the protected bearer source; do not
  put the value in command arguments, configuration, source control or shared logs.
  Existing client configuration must be reviewed/merged separately, never replaced
  wholesale. `profile_written` remains false and `merge_required` remains true.
  OpenCode field shapes follow the current [V2 MCP guide](https://opencode.ai/docs/mcp-servers)
  and [configuration guide](https://opencode.ai/docs/config); OAuth is explicitly
  disabled because this PoC exclusively uses issued header bearers.
- The catalog is bounded to eight pages and 64 unique valid tool identifiers.
  JSON and individual SSE events are bounded to 1 MiB, diagnostic error bodies
  are not retained, and session reinitialization/SSE retries are disabled.
  The diagnostic session is closed; closing it does not free leases.
- `status` reads health and current authorized inventory. It explicitly returns
  `atomic_snapshot: false`, `transport_service_verified: false` and
  `hardware_verified: false`. A ready mock adapter is not proof of systemd/SSH or
  physical readiness. The inventory request ID is retained separately from health.
- `doctor --gateway` additionally validates the protected topology plan and
  reports HTTP, MCP and authorized-inventory checks. The endpoint is selected by
  the caller; the command does not prove that it belongs to the topology host.
  Operational health remains unverified: packages, SSH, services, drivers and
  hardware checks are explicitly skipped. Without `--gateway`, topology doctor
   keeps its previous offline, topology-only behavior and needs no bearer.
- Explicit `doctor --local` adds bounded read-only current-machine OS, package,
  version and generated-unit-state checks. It is not a request to connect to the
  topology host, install dependencies, restart services or probe devices. It can
  combine with `--gateway`; see [local doctor](local-doctor.md). Default invocation
  performs neither local subprocess checks nor remote endpoint checks.
- Redirects/proxies/retries are disabled. The overall `--timeout` bounds the
  complete diagnostic, not each request or catalog page separately. Ctrl-C
  cancels the observation; a failed check never replays a hardware mutation.
  Server diagnostics and reflected credentials never enter output.
- Domain auth errors retain the ordinary CLI error/exit mapping. A transport,
  initialization or catalog failure is not printed as a successful connection;
  partial success is not emitted before the full diagnostic finishes.

## TDD evidence

Derived from the stage-E connect/status/doctor journeys in the specification.
`crates/dutkit/tests/product_gateway.rs` tests actual product gateway and CLI:
MCP compatibility, inventory, explicit doctor checks, revocation, no lease or
adapter operations, and no client profile writes. Runtime RED `2d271dd` failed
with the missing connect command (exit 2); implementation GREEN `4d0c54a` passed.
Doctor opt-in RED `b4c3154`, GREEN `8db6c98`.

`crates/dutkit/tests/network.rs` verifies successful HTTP followed by rejected
MCP, no repeated failed initialization, and suppressed hostile diagnostics.
Deadline regression `64538e6` reproduced two 700 ms requests incorrectly succeeding
under `--timeout 1`; GREEN `97a3a60` bounds the composite operation and exits 5.
Focused suites: **12 network and 5 actual gateway tests PASS** before the final
integrated gate. Coverage percentage is not measured or claimed.

Native proposals are consumed by real OpenCode 2.2.7 and Codex 0.172.0 in the
isolated extended runner, rather than only compared as strings. Latest PASS:
`/tmp/opencode/dutkit-clients-fkvi9ib4/report.json`, including inventory, debug,
UART, shared exchange job and lease conflict. Sixteen Python client guards PASS.
The initial run found an over-broad diagnostic redaction which erased the literal
non-secret environment reference; RED b5a65e9 / GREEN 3b40aa7 preserves only that
exact placeholder, while real credentials and suffixed lookalikes stay redacted.

The seven-scenario SSH acceptance harness now also requires connect/status with
the same read-only/limited-health assertions. Its next actual run must use rebuilt
binaries containing these commands; older transport PASS does not prove them.
