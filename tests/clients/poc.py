#!/usr/bin/env python3
"""Actual binary mock PoC smoke. Private inputs stay outside the source tree."""
import argparse
import base64
import hashlib
import json
import os
import platform
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

from run import ready, stop, write_private


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkit", type=Path, required=True)
    parser.add_argument("--dutkitd", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    temporary_parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    directory = Path(tempfile.mkdtemp(prefix="dutkit-poc-", dir=temporary_parent))
    repo = Path(__file__).resolve().parents[2]
    binaries = {}
    for name in ("dutkit", "dutkitd"):
        path = getattr(args, name).resolve(strict=True)
        shutil.copyfile(path, directory / name)
        (directory / name).chmod(0o700)
        binaries[name] = str(directory / name)
    env = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "NO_COLOR": "1"}
    store = directory / "credentials.json"
    fixture_path = directory / "fixtures.json"
    (directory / "runtime").mkdir(mode=0o700)
    write_private(directory / "lab.toml", (repo / "config/lab.example.toml").read_text())
    fixture = {"schema_version": 1, "devices": [
        {"device_id": "bench-uart-01", "identity": "synthetic-uart", "bytes": [0, 255, 194, 163, 10],
         "test_profiles": ["mock-loopback-v1"]},
        {"device_id": "bench-probe-01", "identity": "synthetic-probe", "bytes": [], "debug_service": {"running": True}},
        {"device_id": "bench-usb-01", "identity": "synthetic-usb", "bytes": []}]}
    write_private(fixture_path, json.dumps(fixture))
    checks = []

    def invoke(command, expected=0):
        result = subprocess.run(command, env=env, cwd=directory, capture_output=True,
                                timeout=15, check=False)
        if result.returncode != expected:
            raise RuntimeError("actual binary returned an unexpected exit status (values suppressed)")
        try:
            return json.loads(result.stdout)
        except ValueError:
            raise RuntimeError("actual binary did not return machine-readable JSON") from None

    invoke([binaries["dutkitd"], "credentials", "init", "--store", str(store)])
    for name, role in (("alice", "tester"), ("bob", "tester"), ("observer", "observer")):
        invoke([binaries["dutkitd"], "credentials", "issue", "--store", str(store),
                "--credential-id", name + "-key", "--principal", name, "--role", role,
                "--token-file", str(directory / (name + ".token"))])
    checks.append("actual-private-credential-provisioning")
    daemon = None
    endpoint = None

    def start():
        nonlocal daemon, endpoint
        daemon = subprocess.Popen([binaries["dutkitd"], "serve", "--config", str(directory / "lab.toml"),
            "--credentials", str(store), "--mock-fixtures", str(fixture_path),
            "--runtime-dir", str(directory / "runtime"), "--listen-port", "0"],
            env=env, cwd=directory, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            start_new_session=True)
        endpoint = ready(daemon, time.monotonic() + 15).removesuffix("/mcp")

    def cli(who, *arguments, expected=0):
        result = invoke([binaries["dutkit"], "--endpoint", endpoint, "--token-file",
                         str(directory / (who + ".token")), "--output", "json", *arguments], expected)
        if result.get("ok") != (expected == 0):
            raise RuntimeError("actual CLI envelope does not match expected outcome")
        return result

    try:
        start()
        assert cli("alice", "health")["data"]["backend"] == "mock"
        connected = cli("alice", "connect")["data"]
        assert connected["mcp_compatible"] is True and connected["profile_written"] is False
        status = cli("alice", "status")["data"]
        assert status["backend"] == "mock" and status["atomic_snapshot"] is False
        assert status["hardware_verified"] is False and len(status["devices"]) == 3
        invoke([binaries["dutkit"], "--output", "json", "init", "--topology", str(directory / "topology.toml")])
        doctor = cli("alice", "doctor", "--topology", str(directory / "topology.toml"), "--host", "compute", "--gateway")["data"]
        assert doctor["scope"] == "plan_and_gateway_diagnostics"
        assert doctor["operational_health_verified"] is False
        checks.append("read-only-connect-status-and-explicit-gateway-doctor")
        assert len(cli("observer", "devices", "list")["data"]) == 3
        debug = cli("observer", "debug", "status", "bench-probe-01")["data"]
        assert debug["backend"] == "mock" and debug["service_state"] == "running"
        checks.append("observer-read-only-explicit-mock-debug-status")
        assert cli("observer", "lease", "acquire", "bench-uart-01", expected=3)["error"]["code"] == "FORBIDDEN"
        lease = cli("alice", "lease", "acquire", "bench-uart-01")["data"]["lease_id"]
        assert cli("bob", "lease", "acquire", "bench-probe-01", expected=4)["error"]["code"] == "BUSY"
        assert cli("bob", "uart", "logs", "bench-uart-01", "--lease", lease, expected=3)["error"]["code"] == "FORBIDDEN"
        logs = cli("alice", "uart", "logs", "bench-uart-01", "--lease", lease)["data"]
        assert logs["untrusted"] is True
        assert base64.b64decode(logs["data_base64"], validate=True) == bytes([0, 255, 194, 163, 10])
        cli("alice", "lease", "renew", lease)
        assert cli("alice", "uart", "logs", "bench-uart-01", "--lease", lease,
                   "--cursor", logs["next_cursor"])["data"]["data_base64"] == ""
        checks.append("auth-group-conflict-binary-logs-renew-and-owner-isolation")
        exchange = ["uart", "test-exchange", "bench-uart-01", "--lease-id", lease,
                    "--profile", "mock-loopback-v1", "--idempotency-key", "poc-one-shot"]
        job = cli("alice", *exchange)["data"]["job_id"]
        assert cli("alice", *exchange)["data"]["job_id"] == job
        deadline = time.monotonic() + 5
        while True:
            state = cli("alice", "jobs", "status", job)["data"]["state"]
            if state not in ("queued", "running"):
                assert state == "succeeded"
                break
            if time.monotonic() >= deadline:
                raise RuntimeError("mock job did not settle within the acceptance deadline")
            time.sleep(0.01)  # Explicit read-only job status polling, never mutation replay.
        assert cli("alice", *exchange, "--timeout-ms", "2000", expected=2)["error"]["code"] == "INVALID_ARGUMENT"
        checks.append("durable-job-key-replay-and-conflicting-parameters")
        cli("alice", "lease", "release", lease)
        successor = cli("alice", "lease", "acquire", "bench-uart-01")["data"]["lease_id"]
        assert cli("alice", "uart", "logs", "bench-uart-01", "--lease", successor)["data"]["data_base64"] == ""
        assert cli("alice", "uart", "logs", "bench-uart-01", "--lease", successor,
                   "--cursor", logs["next_cursor"], expected=2)["error"]["code"] == "INVALID_ARGUMENT"
        checks.append("same-principal-successor-lease-has-no-previous-history")
        stop(daemon)
        daemon.stderr.close()
        daemon = None
        fixture["devices"][0]["bytes"] = []
        fixture["devices"][0]["log_source"] = "mock-uart-ticks-v1"
        fixture_path.write_text(json.dumps(fixture))
        start()
        assert cli("alice", *exchange)["data"]["job_id"] == job
        assert cli("alice", "lease", "renew", successor, expected=4)["error"]["code"] == "LEASE_EXPIRED"
        restarted = cli("alice", "lease", "acquire", "bench-uart-01")["data"]["lease_id"]
        assert cli("alice", "uart", "logs", "bench-uart-01", "--lease", restarted,
                   "--cursor", logs["next_cursor"], expected=2)["error"]["code"] == "INVALID_ARGUMENT"
        checks.append("restart-invalidates-old-leases-and-cursors-but-preserves-job-key")
        # A genuine idle timer is covered independently by worker counters in
        # Rust tests. Here verify the same source through actual product binaries.
        time.sleep(0.35)
        timed = cli("alice", "uart", "logs", "bench-uart-01", "--lease", restarted)["data"]
        received = base64.b64decode(timed["data_base64"], validate=True)
        assert received and len(received) % 4 == 0
        assert received == bytes([0, 255, 84, 10]) * (len(received) // 4)
        assert timed["untrusted"] is True
        cli("alice", "lease", "renew", restarted)
        tail = cli("alice", "uart", "logs", "bench-uart-01", "--lease", restarted,
                   "--cursor", timed["next_cursor"])["data"]
        assert tail["next_cursor"].split("-")[0] == timed["next_cursor"].split("-")[0]
        checks.append("timed-mock-source-and-renew-private-cursor")
        invoke([binaries["dutkitd"], "credentials", "revoke", "--store", str(store),
                "--credential-id", "alice-key"])
        assert cli("alice", "health", expected=3)["error"]["code"] == "UNAUTHORIZED"
        checks.append("actual-admin-revoke-observed-by-running-gateway")
        report = {"ok": True, "scope": "local-mock-product-binaries", "checks": checks,
                  "host": {"system": platform.system(), "release": platform.release(),
                           "architecture": platform.machine()},
                  "binary_sha256": {name: hashlib.sha256(Path(path).read_bytes()).hexdigest()
                                    for name, path in binaries.items()},
                  "not_verified": ["physical-hardware", "power-loss", "LAN-NAT", "systemd-udev"]}
        write_private(directory / "report.json", json.dumps(report, indent=2) + "\n")
        print(json.dumps({**report, "private_artifacts": str(directory)}))
    finally:
        if daemon is not None:
            stop(daemon)
            daemon.stderr.close()


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, AssertionError, subprocess.SubprocessError):
        print(json.dumps({"ok": False, "error": "mock PoC smoke failed; values suppressed"}))
        raise SystemExit(1)
