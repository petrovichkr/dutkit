#!/usr/bin/env python3
"""Actual-client acceptance in an owned network/mount namespace. No Cargo build."""

import argparse
import base64
import hashlib
import json
import os
import platform
from pathlib import Path
import re
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from local_llm import LocalLLM, find_envelope, successful_envelope


def write_private(path, value):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with path.open("x", encoding="utf-8") as stream:
        os.chmod(path, 0o600)
        stream.write(value)


def isolated_env(root):
    env = {"PATH": "/usr/local/bin:/usr/bin:/bin:/opt/openai-codex/bin", "LANG": "C.UTF-8",
           "TERM": "dumb", "NO_COLOR": "1"}
    for key, child in {"HOME": "home", "CODEX_HOME": "codex", "XDG_CONFIG_HOME": "config",
                       "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state",
                       "XDG_CACHE_HOME": "cache", "XDG_RUNTIME_DIR": "runtime"}.items():
        directory = root / child
        directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        env[key] = str(directory)
    return env


def stop(process):
    # Only the process group created by this runner; never service discovery/stop.
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=3)


def redact(text, token):
    text = text.replace(token, "[REDACTED]") if token else text
    text = text.replace("fixture-not-a-secret", "[REDACTED]")
    # This one literal contains no credential and must remain usable in native
    # config proposals. Exact equality only: a suffix or another variable is not
    # an escape hatch for a real bearer value.
    return re.sub(r"(?i)Bearer\s+[^\s\"']+", lambda match:
                  match.group(0) if match.group(0) == "Bearer {env:DUTKIT_MCP_BEARER}"
                  else "Bearer [REDACTED]", text)


def command(args, cwd, env, root, label, timeout=60, token="", expected_code=0):
    process = subprocess.Popen(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               start_new_session=True)
    try:
        out, err = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        stop(process)
        raise RuntimeError(f"{label}: bounded client timeout") from None
    out = redact(out.decode(errors="replace"), token)
    err = redact(err.decode(errors="replace"), token)
    write_private(root / f"{label}.stdout", out)
    write_private(root / f"{label}.stderr", err)
    if process.returncode != expected_code:
        raise RuntimeError(f"{label}: exit {process.returncode}, expected {expected_code}; inspect private redacted logs")
    return out


def ready(process, deadline):
    """Wait for a pipe event, not files or another agent; no startup retries."""
    data = b""
    with selectors.DefaultSelector() as selector:
        selector.register(process.stderr, selectors.EVENT_READ)
        while time.monotonic() < deadline:
            events = selector.select(max(0, deadline - time.monotonic()))
            if not events:
                break
            chunk = os.read(process.stderr.fileno(), 4096)
            if not chunk:
                raise RuntimeError("daemon exited before ready")
            data += chunk
            if len(data) > 65536:
                raise RuntimeError("daemon startup diagnostics exceeded bound")
            while b"\n" in data:
                line, data = data.split(b"\n", 1)
                try:
                    event = json.loads(line)
                except ValueError:
                    continue
                if event.get("event") == "ready":
                    address = event.get("address", "")
                    if not re.fullmatch(r"127\.0\.0\.1:[1-9][0-9]{0,4}", address):
                        raise RuntimeError("non-loopback or invalid daemon ready address")
                    if int(address.split(":")[1]) > 65535:
                        raise RuntimeError("invalid daemon port")
                    return "http://" + address + "/mcp"
    raise RuntimeError("daemon readiness timed out")


def native_profile(client, profile, endpoint):
    import tomllib
    if not isinstance(profile, dict):
        raise ValueError("native profile proposal is missing or invalid")
    if len(json.dumps(profile)) > 8192:
        raise ValueError("native profile proposal exceeds bound")
    if client == "opencode":
        config = profile.get("configuration", {})
        if (profile.get("format") != "json" or set(config) != {"$schema", "mcp"}
                or config["$schema"] != "https://opencode.ai/config.json"):
            raise ValueError("invalid native OpenCode proposal")
        expected = {"servers": {"dutkit": {"type": "remote", "url": endpoint,
            "oauth": False, "protocol": "legacy", "codemode": False,
            "headers": {"Authorization": "Bearer {env:DUTKIT_MCP_BEARER}"}}}}
        if config["mcp"] != expected:
            raise ValueError("native OpenCode endpoint/auth profile differs")
        return config["mcp"]
    if profile.get("format") != "toml":
        raise ValueError("invalid native Codex proposal")
    config = tomllib.loads(profile.get("contents", ""))
    if config != {"mcp_servers": {"dutkit": {"url": endpoint,
            "bearer_token_env_var": "DUTKIT_MCP_BEARER"}}}:
        raise ValueError("native Codex endpoint/auth profile differs")
    return config["mcp_servers"]["dutkit"]


def configure(client, root, endpoint, llm, tool="lab_health", profile=None, steps=None):
    proposed = native_profile(client, profile, endpoint) if profile is not None else None
    if client == "opencode":
        config = {"$schema": "https://opencode.ai/config.json", "snapshots": False,
                  "model": "fixture/fixture", "warming": False,
                  "policies": [{"action": "provider.use", "resource": "*", "effect": "deny"},
                               {"action": "provider.use", "resource": "fixture", "effect": "allow"}],
                   "permissions": [{"action": "*", "resource": "*", "effect": "deny"}] + [
                       {"action": "dutkit_" + name, "resource": "*", "effect": "allow"}
                       for name in ([step[0] for step in steps] if steps else [tool])],
                  "providers": {"fixture": {"name": "Local deterministic test fixture",
                      "package": "@opencode/ai/providers/openai-compatible",
                      "env": ["DUTKIT_FIXTURE_KEY"],
                      "settings": {"baseURL": llm, "apiKey": "fixture-not-a-secret"},
                      "models": {"fixture": {"limit": {"context": 32000, "output": 1024},
                                             "capabilities": {"tools": True}}}}}}
        if endpoint:
            config["mcp"] = {"servers": {"dutkit": {"type": "remote", "url": endpoint,
                "oauth": False, "protocol": "legacy", "codemode": False,
                "headers": {"Authorization": "Bearer {env:DUTKIT_ACCEPTANCE_TOKEN}"},
                "timeout": {"startup": 10000, "catalog": 10000, "execution": 10000}}}}
        if proposed is not None:
            config["mcp"] = proposed
        # Use the runner's private XDG home, never the user's global home.
        write_private(root / "config" / "opencode" / "opencode.json", json.dumps(config))
    else:
        config = f'''model = "fixture"
model_provider = "fixture"
approval_policy = "never"
sandbox_mode = "read-only"
web_search = "disabled"
check_for_update_on_startup = false
[analytics]
enabled = false
[feedback]
enabled = false
[features]
shell_tool = false
enable_request_compression = false
[model_providers.fixture]
name = "Local deterministic test fixture"
base_url = {json.dumps(llm)}
wire_api = "responses"
env_key = "DUTKIT_FIXTURE_KEY"
requires_openai_auth = false
supports_websockets = false
request_max_retries = 0
stream_max_retries = 0
'''
        if endpoint:
            bearer_variable = proposed["bearer_token_env_var"] if proposed is not None else "DUTKIT_ACCEPTANCE_TOKEN"
            config += f'''[mcp_servers.dutkit]
url = {json.dumps(endpoint)}
bearer_token_env_var = {json.dumps(bearer_variable)}
required = true
enabled_tools = [{json.dumps(tool)}]
startup_timeout_sec = 10
tool_timeout_sec = 10
[mcp_servers.dutkit.tools.{tool}]
approval_mode = "approve"
'''
        write_private(root / "codex" / "config.toml", config)


def native_tool_envelope(output, client, tool, error_code=None):
    for line in output.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if client == "opencode":
            part = event.get("part", {})
            state = part.get("state", {})
            if event.get("type") == "tool_use" and part.get("tool") == "dutkit_" + tool:
                # OpenCode maps MCP isError to a native error event, preserving
                # the DutKit envelope as JSON in the error message.
                if error_code is not None and state.get("status") == "error":
                    return find_envelope(state.get("error"), error_code)
                if error_code is None and state.get("status") == "completed":
                    return find_envelope(state.get("output"))
        else:
            item = event.get("item", {})
            if (event.get("type") == "item.completed" and item.get("type") == "mcp_tool_call"
                    and item.get("server") == "dutkit" and item.get("tool") == tool
                    and item.get("status") == "completed" and not item.get("error")):
                return find_envelope(item.get("result"))
    return None


def run_client(client, workspace, endpoint, token, smoke, tool="lab_health", arguments=None,
               profile=None, steps=None, prompt=None):
    root = workspace / client
    env = isolated_env(root)
    project = root / "project"
    project.mkdir(mode=0o700)
    env["DUTKIT_ACCEPTANCE_TOKEN"] = token
    if profile is not None:
        env["DUTKIT_MCP_BEARER"] = token
    env["DUTKIT_FIXTURE_KEY"] = "fixture-not-a-secret"
    with LocalLLM(smoke=smoke, tool=tool, arguments=arguments, steps=steps) as llm:
        configure(client, root, endpoint, llm.url, tool=tool, profile=profile, steps=steps)
        version = command([client, "--version"], project, env, root, "version", timeout=10).strip()
        if client == "opencode":
            args = [client, "run", "--standalone", "--format", "json", "--model", "fixture/fixture"]
        else:
            args = [client, "exec", "--skip-git-repo-check", "--ephemeral", "--json", "--color", "never"]
        args += [prompt or (f"Call the dutkit {tool} tool once with {json.dumps(arguments or {})}. Do not run shell commands."
                           if endpoint else "Reply briefly. Do not use tools.")]
        try:
            output = command(args, project, env, root, "invocation", token=token)
        finally:
            write_private(root / "fixture.json", redact(json.dumps({
                "errors": llm.errors, "offered_tools": llm.offered_tools,
                "tool_results": llm.results,
                "local_inference_requests": llm.requests}), token))
        if llm.errors:
            raise RuntimeError(f"{client}: local inference fixture rejected the client request")
        if steps is not None:
            if len(llm.results) != len(steps) or len(llm.catalog) != len(steps):
                raise RuntimeError(f"{client}: scripted session did not complete every step")
            calls = []
            for name, result, (step_tool, _, error_code) in zip(llm.catalog, llm.results, steps):
                envelope = find_envelope(result, error_code)
                if not envelope or envelope != native_tool_envelope(output, client, step_tool, error_code):
                    raise RuntimeError(f"{client}: native {step_tool} event does not match inference output")
                calls.append({"model_visible_tool": name,
                              "native_status": "error" if error_code else "completed",
                              "tool_envelope": envelope})
            return {"client": client, "version": version, "calls": calls}
        if smoke:
            if not llm.requests or "fixture complete" not in output:
                raise RuntimeError(f"{client}: local inference smoke was not observed")
        elif not llm.catalog or not successful_envelope(llm.results):
            raise RuntimeError(f"{client}: missing catalog or successful product envelope in actual tool output")
        native = native_tool_envelope(output, client, tool)
        if not smoke and (not native or native != find_envelope(llm.results)):
            raise RuntimeError(f"{client}: native completed MCP tool event does not match the inference tool output")
        write_private(root / "catalog.json", json.dumps({"source": "actual-client-model-request",
                      "tools": llm.catalog, "successful_tool_envelope": successful_envelope(llm.results),
                      "native_tool_completed": native is not None}))
        return {"client": client, "version": version, "result": "PASS",
                "scope": "inference-fixture-only" if smoke else "catalog-and-" + tool,
                "model_visible_tools": llm.catalog, "local_inference_requests": llm.requests,
                "tool_envelope": find_envelope(llm.results)}


def uart_evidence(data, lease_id, timed):
    raw = base64.b64decode(data.get("data_base64", ""), validate=True)
    if data.get("untrusted") is not True or data.get("lease_id") != lease_id or len(raw) > 4096:
        raise RuntimeError("UART evidence violates its bounded private scope")
    if timed:
        if not raw or len(raw) % 4 or raw != bytes([0, 255, 84, 10]) * (len(raw) // 4):
            raise RuntimeError("UART evidence differs from the fixed timed source")
    elif raw != bytes([0, 255, 194, 163, 10]):
        raise RuntimeError("UART evidence differs from the fixed one-shot fixture")
    return len(raw)


def cross_lease(workspace, endpoint, alice_token, bob_token, timed=False):
    root = workspace / "cross-lease"
    acquired = run_client("opencode", root, endpoint, alice_token, False, tool="lab_acquire",
                          arguments={"device_id": "bench-uart-01", "ttl_seconds": 60})
    if acquired["tool_envelope"]["data"].get("group_id") != "bench-board-01":
        raise RuntimeError("MCP acquire returned an unexpected physical resource group")
    lease_id = acquired["tool_envelope"]["data"].get("lease_id")
    if not isinstance(lease_id, str) or not re.fullmatch(r"[A-Za-z0-9_-]+", lease_id):
        raise RuntimeError("MCP acquire did not return a valid lease_id")
    cli_root = root / "cli"
    env = isolated_env(cli_root)
    cli_version = command(["/acceptance/dutkit", "--version"], cli_root, env, cli_root,
                          "version", timeout=10).strip()
    base = ["/acceptance/dutkit", "--endpoint", endpoint.removesuffix("/mcp"),
            "--output", "json", "--timeout", "10"]
    bob = base + ["--token-file", "/acceptance/bob-token"]
    alice = base + ["--token-file", "/acceptance/token"]
    connected = json.loads(command(alice + ["connect"], cli_root, env, cli_root,
                                   "native-profile-plans", timeout=15, token=alice_token))
    if connected.get("ok") is not True or connected["data"].get("profile_written") is not False:
        raise RuntimeError("actual connect did not return read-only native profile proposals")
    profiles = connected["data"]["profile_plans"]
    if (profiles.get("credentials_embedded") is not False or profiles.get("merge_required") is not True
            or profiles.get("required_environment") != "DUTKIT_MCP_BEARER"):
        raise RuntimeError("actual connect returned unsafe profile metadata")
    for client in ("opencode", "codex"):
        native_profile(client, profiles.get(client), endpoint)
    inventory = json.loads(command(alice + ["devices", "list"], cli_root, env, cli_root,
                                   "inventory", timeout=15, token=alice_token))
    expected_ids = sorted(item["device_id"] for item in inventory["data"])
    debug = json.loads(command(alice + ["debug", "status", "bench-probe-01"], cli_root, env, cli_root,
                              "debug-status", timeout=15, token=alice_token))["data"]
    if debug.get("service_state") != "running" or debug.get("backend") != "mock":
        raise RuntimeError("actual CLI did not expose the explicitly configured mock debug status")
    uart = json.loads(command(alice + ["uart", "logs", "bench-uart-01", "--lease", lease_id],
                             cli_root, env, cli_root, "uart", timeout=15, token=alice_token))
    # Allow bounded read-only observation while the genuine 100ms timer starts;
    # no acquisition or mutation is repeated. Rust idle-counter tests independently
    # prove that reads do not trigger collection.
    if timed and not uart["data"].get("data_base64"):
        time.sleep(0.25)
        uart = json.loads(command(alice + ["uart", "logs", "bench-uart-01", "--lease", lease_id],
            cli_root, env, cli_root, "uart-after-timer", timeout=15, token=alice_token))
    last_bytes = uart_evidence(uart["data"], lease_id, timed)
    client_operations = []
    exchange_jobs = []
    for client in ("opencode", "codex"):
        listed = run_client(client, root / (client + "-inventory"), endpoint, alice_token, False,
                            tool="lab_list_devices", profile=profiles[client])
        if sorted(item["device_id"] for item in listed["tool_envelope"]["data"]) != expected_ids:
            raise RuntimeError("actual MCP client inventory differs from the real CLI")
        debugged = run_client(client, root / (client + "-debug"), endpoint, alice_token, False,
                              tool="debug_status", arguments={"device_id": "bench-probe-01"}, profile=profiles[client])
        if debugged["tool_envelope"]["data"] != debug:
            raise RuntimeError("actual MCP client debug status differs from the real CLI")
        logs = run_client(client, root / (client + "-uart"), endpoint, alice_token, False,
                          tool="uart_read_logs", arguments={"device_id": "bench-uart-01", "lease_id": lease_id}, profile=profiles[client])
        data = logs["tool_envelope"]["data"]
        received = uart_evidence(data, lease_id, timed)
        if timed and received <= last_bytes:
            raise RuntimeError("background timed history did not advance between native clients")
        last_bytes = received
        exchanged = run_client(client, root / (client + "-exchange"), endpoint, alice_token, False,
                               tool="uart_test_exchange", arguments={"device_id": "bench-uart-01",
                                   "lease_id": lease_id, "test_profile_id": "mock-loopback-v1",
                                   "timeout_ms": 1000, "idempotency_key": "actual-client-one-shot"}, profile=profiles[client])
        exchange_jobs.append(exchanged["tool_envelope"]["data"]["job_id"])
        client_operations.append({"client": client, "inventory": listed, "debug": debugged,
                                  "uart": logs, "exchange": exchanged})
    if exchange_jobs[0] != exchange_jobs[1]:
        raise RuntimeError("actual MCP clients did not resolve the same principal/key to the same job")
    deadline = time.monotonic() + 5
    index = 0
    while True:
        job = json.loads(command(alice + ["jobs", "status", exchange_jobs[0]], cli_root, env, cli_root,
                                 "exchange-status-" + str(index), timeout=15, token=alice_token))
        if job["data"].get("state") not in ("queued", "running"):
            break
        if time.monotonic() >= deadline:
            raise RuntimeError("fixed mock job did not settle within the acceptance deadline")
        index += 1
        time.sleep(0.01)  # Read-only status queries; no exchange submission is retried.
    if job["data"].get("state") != "succeeded":
        raise RuntimeError("fixed immediate mock exchange did not settle successfully")
    conflict = command(bob + ["lease", "acquire", "bench-probe-01", "--ttl", "60"],
                       cli_root, env, cli_root, "bob-busy", timeout=15, token=bob_token, expected_code=4)
    conflict = json.loads(conflict)
    if conflict.get("ok") is not False or conflict.get("error", {}).get("code") != "BUSY":
        raise RuntimeError("real CLI did not return BUSY for MCP-held physical resource group")
    released = command(alice + ["lease", "release", lease_id], cli_root, env, cli_root,
                       "alice-release", timeout=15, token=alice_token)
    if not successful_envelope(released):
        raise RuntimeError("real CLI did not confirm release of MCP-acquired lease")
    acquired_bob = command(bob + ["lease", "acquire", "bench-probe-01", "--ttl", "60"],
                           cli_root, env, cli_root, "bob-acquire", timeout=15, token=bob_token)
    envelope = find_envelope(acquired_bob)
    if not envelope:
        raise RuntimeError("real CLI could not acquire after MCP lease release")
    bob_lease = envelope["data"].get("lease_id")
    if not isinstance(bob_lease, str) or not re.fullmatch(r"[A-Za-z0-9_-]+", bob_lease):
        raise RuntimeError("real CLI acquire returned invalid lease_id")
    if timed:
        stale = json.loads(command(bob + ["uart", "logs", "bench-uart-01", "--lease", bob_lease,
            "--cursor", uart["data"]["next_cursor"]], cli_root, env, cli_root, "successor-stale-cursor",
            timeout=15, token=bob_token, expected_code=2))
        if stale.get("error", {}).get("code") != "INVALID_ARGUMENT":
            raise RuntimeError("successor inherited the earlier timed history scope")
    released = command(bob + ["lease", "release", bob_lease], cli_root, env, cli_root,
                       "bob-release", timeout=15, token=bob_token)
    if not successful_envelope(released):
        raise RuntimeError("real CLI did not confirm final release")
    report = {"result": "PASS", "scope": "opencode-MCP-acquire-to-real-CLI-BUSY",
              "mcp_acquire": acquired, "cli_conflict": conflict,
              "group": "bench-board-01", "different_principals": ["alice", "bob"],
              "different_interfaces": ["bench-uart-01", "bench-probe-01"],
               "cli_version": cli_version,
               "client_operations": client_operations, "exchange_job": job["data"],
                "native_profiles_from_actual_connect": True,
                "uart_source": "mock-uart-ticks-v1" if timed else "one-shot-fixture",
                "successor_cursor_isolated": True if timed else None,
              "cli_busy_exit": 4, "after_release_acquire": "PASS", "final_release": "PASS"}
    write_private(root / "report.json", json.dumps(report, indent=2) + "\n")
    return report


def named_stand(workspace, endpoint, alice_token, bob_token):
    stand = "uart-stand"  # Configured by tests/stand_demo/lab.toml.
    acquire = "lab_stand_acquire"
    release = "lab_stand_release"

    def select_stand(catalog):
        matching = [entry for entry in catalog if entry["stand_id"] == stand]
        if len(matching) != 1 or matching[0]["state"] != "available":
            raise ValueError("configured stand missing or unavailable")
        return {"stand_id": matching[0]["stand_id"], "ttl_seconds": 120}

    def lease_args(grant):
        if grant["stand_id"] != stand or grant["state"] != "active" or not grant["lease_id"]:
            raise ValueError("expected an active lease of the configured stand")
        return {"lease_id": grant["lease_id"]}

    def session(label, token, steps, prompt):
        return run_client("opencode", workspace / label, endpoint, token, False,
                          steps=steps, prompt=prompt + " Do not run shell commands.")

    alice = session("alice-discover-acquire", alice_token, [
        ("lab_list_stands", {}, None), (acquire, select_stand, None),
    ], f"List DutKit stands and acquire the available {stand} by its returned stand_id.")
    alice_lease = lease_args(alice["calls"][1]["tool_envelope"]["data"])
    acquire_args = {"stand_id": stand, "ttl_seconds": 120}
    busy = session("bob-busy", bob_token, [(acquire, acquire_args, "BUSY")],
                   f"Try to acquire {stand} once.")
    released = session("alice-release", alice_token, [(release, alice_lease, None)],
                       f"Release your DutKit stand lease {alice_lease['lease_id']}.")
    bob = session("bob-successor", bob_token, [
        (acquire, acquire_args, None), (release, lease_args, None),
    ], f"Acquire {stand} by stand_id and release the new lease.")
    bob_lease = lease_args(bob["calls"][0]["tool_envelope"]["data"])
    if bob_lease == alice_lease:
        raise RuntimeError("successor reused the original lease")
    for call, lease in [(released["calls"][0], alice_lease), (bob["calls"][1], bob_lease)]:
        data = call["tool_envelope"]["data"]
        if data["state"] != "released" or data["lease_id"] != lease["lease_id"]:
            raise RuntimeError("expected release of the granted lease")
    return {"stand_id": stand, "result": "PASS", "alice_discover_acquire": alice,
            "bob_busy": busy, "alice_release": released, "bob_successor": bob}


def inside(args):
    workspace = Path("/acceptance")
    endpoint = None
    token = ""
    bob_token = ""
    daemon = None
    env = isolated_env(workspace / "daemon-env")
    try:
        if not args.probe_inference:
            token = os.urandom(32).hex()
            write_private(workspace / "token", token + "\n")
            store = {"schema_version": 1, "credentials": [{"credential_id": "alice",
                "principal": "alice", "role": "tester",
                "sha256": hashlib.sha256(bytes.fromhex(token)).hexdigest()}]}
            if args.cross_lease or args.named_stand:
                bob_token = os.urandom(32).hex()
                write_private(workspace / "bob-token", bob_token + "\n")
                store["credentials"].append({"credential_id": "bob", "principal": "bob", "role": "tester",
                    "sha256": hashlib.sha256(bytes.fromhex(bob_token)).hexdigest()})
            write_private(workspace / "credentials.json", json.dumps(store))
            fixtures = {"schema_version": 1, "devices": [
                {"device_id": name, "identity": "client-acceptance-" + name, "bytes": []}
                for name in ("bench-uart-01", "bench-probe-01", "bench-usb-01")]}
            if args.cross_lease:
                fixtures["devices"][0]["bytes"] = [0, 255, 194, 163, 10]
                if args.timed_source:
                    fixtures["devices"][0]["bytes"] = []
                    fixtures["devices"][0]["log_source"] = "mock-uart-ticks-v1"
                fixtures["devices"][0]["test_profiles"] = ["mock-loopback-v1"]
                fixtures["devices"][1]["debug_service"] = {"running": True}
            config = Path("/repo/config/lab.example.toml")
            if args.named_stand:
                config = Path("/repo/tests/stand_demo/lab.toml")
                fixtures["devices"] = [
                    {"device_id": "demo-uart", "identity": "native-stand-demo", "bytes": []}]
            write_private(workspace / "fixtures.json", json.dumps(fixtures))
            write_private(workspace / "lab.toml", config.read_text())
            (workspace / "dutkit-runtime").mkdir(mode=0o700)
            daemon = subprocess.Popen(["/acceptance/dutkitd", "serve", "--config", "/acceptance/lab.toml",
                "--credentials", "/acceptance/credentials.json", "--runtime-dir", "/acceptance/dutkit-runtime",
                "--mock-fixtures", "/acceptance/fixtures.json", "--listen-port", "0"],
                env=env, cwd=workspace, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                start_new_session=True)
            endpoint = ready(daemon, time.monotonic() + 15)
        clients = ["opencode", "codex"] if args.client == "all" else [args.client]
        results = [] if args.named_stand else [
            run_client(client, workspace, endpoint, token, args.probe_inference) for client in clients]
        commit = subprocess.run(["git", "-C", "/repo", "rev-parse", "HEAD"], env=env,
                                check=True, capture_output=True, text=True, timeout=5).stdout.strip()
        binary_hashes = {}
        for name in ("dutkitd", "dutkit"):
            if (workspace / name).is_file():
                with (workspace / name).open("rb") as binary:
                    binary_hashes[name] = hashlib.file_digest(binary, "sha256").hexdigest()
        report = {"network": "private-loopback-only", "results": results,
                  "host": {"system": platform.system(), "release": platform.release(),
                           "architecture": platform.machine()},
                  "source_commit": commit, "source_note": "working tree may contain uncommitted changes",
                  "binary_sha256": binary_hashes, "opencode_mcp_profile": "legacy"}
        if args.cross_lease:
            report["cross_lease"] = cross_lease(workspace, endpoint, token, bob_token, args.timed_source)
        if args.named_stand:
            report["named_stand"] = named_stand(workspace, endpoint, token, bob_token)
        write_private(workspace / "report.json", json.dumps(report, indent=2) + "\n")
        print(json.dumps(report))
    finally:
        if daemon:
            stop(daemon)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkitd", type=Path, help="already built product binary (never compiles)")
    parser.add_argument("--client", choices=["all", "opencode", "codex"], default="all")
    parser.add_argument("--dutkit", type=Path, help="already built CLI binary, required with --cross-lease")
    parser.add_argument("--cross-lease", action="store_true", help="after health, actual OpenCode acquire then real CLI BUSY")
    parser.add_argument("--timed-source", action="store_true", help="with --cross-lease, verify continuous fixed mock ticks through both real clients")
    parser.add_argument("--probe-inference", action="store_true", help="test local LLM wiring only, NOT MCP acceptance")
    parser.add_argument("--named-stand", action="store_true", help="OpenCode named-stand discovery and handoff")
    parser.add_argument("--scratch-dir", type=Path, default=Path("/tmp/opencode"),
                        help="existing parent for the private run directory")
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.timed_source and (not args.cross_lease or args.probe_inference):
        parser.error("--timed-source requires --cross-lease and product binaries")
    if args.named_stand and (args.client != "opencode" or args.cross_lease or args.probe_inference):
        parser.error("--named-stand requires --client opencode and runs on its own")
    os.umask(0o077)
    if args.inside:
        if os.environ.get("DUTKIT_CLIENT_NAMESPACE") != "1":
            parser.error("internal mode requires owned launcher")
        inside(args)
        return
    if args.cross_lease and (args.probe_inference or not args.dutkit or not args.dutkit.is_file()):
        parser.error("--cross-lease needs --dutkit BUILT_BINARY and cannot use --probe-inference")
    if not args.probe_inference and (not args.dutkitd or not args.dutkitd.is_file()):
        parser.error("--dutkitd must name an already built product daemon")
    if not shutil.which("bwrap"):
        parser.error("bubblewrap is required; refusing unsandboxed fallback")
    repo = Path(__file__).resolve().parents[2]
    workspace = Path(tempfile.mkdtemp(prefix="dutkit-clients-", dir=args.scratch_dir.resolve()))
    cmd = ["bwrap", "--unshare-net", "--unshare-pid", "--unshare-ipc", "--unshare-uts",
           "--die-with-parent", "--new-session", "--proc", "/proc", "--dev", "/dev",
           "--tmpfs", "/tmp", "--dir", "/etc", "--dir", "/run", "--dir", "/home"]
    for path in ("/usr", "/bin", "/lib", "/lib64", "/opt/openai-codex"):
        if Path(path).exists():
            cmd += ["--ro-bind", path, path]
    cmd += ["--ro-bind", str(repo), "/repo", "--bind", str(workspace), "/acceptance"]
    if args.dutkitd:
        cmd += ["--ro-bind", str(args.dutkitd.resolve()), "/acceptance/dutkitd"]
    if args.cross_lease:
        cmd += ["--ro-bind", str(args.dutkit.resolve()), "/acceptance/dutkit"]
    cmd += ["--clearenv", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "HOME", "/acceptance",
            "--setenv", "DUTKIT_CLIENT_NAMESPACE", "1", "--chdir", "/acceptance",
            "/usr/bin/python3", "-B", "/repo/tests/clients/run.py", "--inside", "--client", args.client]
    if args.probe_inference:
        cmd += ["--probe-inference"]
    if args.cross_lease:
        cmd += ["--cross-lease"]
    if args.timed_source:
        cmd += ["--timed-source"]
    if args.named_stand:
        cmd += ["--named-stand"]
    print(f"Private artifacts: {workspace}", file=sys.stderr)
    # Outer bound includes daemon startup, two clients, catalog and shutdown.
    process = subprocess.Popen(cmd, start_new_session=True)
    try:
        code = process.wait(timeout=300 if args.cross_lease or args.named_stand else 210)
    except (subprocess.TimeoutExpired, KeyboardInterrupt):
        stop(process)
        raise RuntimeError("acceptance runner interrupted or timed out") from None
    raise SystemExit(code)


if __name__ == "__main__":
    try:
        main()
    except ValueError:
        print("client acceptance: invalid native profile or acceptance metadata", file=sys.stderr)
        raise SystemExit(1)
    except (RuntimeError, OSError) as error:
        print(f"client acceptance: {error}", file=sys.stderr)
        raise SystemExit(1)
