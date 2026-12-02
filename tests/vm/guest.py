#!/usr/bin/env python3
"""Runs only as root INSIDE the disposable Debian guest, never on the host."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

UNIT = "dutkit-fixture.service"
TRANSPORT_UNIT = "dutkit-vmlan-compute-transport.service"
FIXTURE = Path("/fixture")
ENV = {"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "LANG": "C.UTF-8", "NO_COLOR": "1"}


class CommandFailure(RuntimeError):
    def __init__(self, executable, status):
        super().__init__("unexpected command status (private output suppressed)")
        self.executable = executable
        self.status = status


def require_guest(nonce, marker=Path("/etc/dutkit-vm-fixture")):
    # Refuse before any mutation (including cleanup) if run accidentally on a host.
    import re
    if not re.fullmatch(r"[0-9a-f]{32}", nonce) or marker.read_text().strip() != nonce:
        raise ValueError("not the task-owned fixture guest")


def command_supported(help_text, command):
    import re
    return re.search(r"(?m)^  " + re.escape(command) + r"\s", help_text) is not None


def validate_local_doctor(data):
    assert data["scope"] == "local_machine"
    assert data["operational_health_verified"] is False
    statuses = {check["id"]: check["status"] for check in data["checks"]}
    for check in ("target_os", "ssh_version", "systemd_version", "package_openssh_client",
                  "package_openssh_server", "package_systemd"):
        assert statuses[check] == "pass", "required guest diagnostic did not pass"
    # The pinned stock cloud image has no tmux or generated DutKit transport unit.
    # A successful envelope must not turn these failures into operational health.
    assert statuses["package_tmux"] == "fail"
    assert statuses["local_service"] in ("warn", "fail", "skipped")
    return statuses


def no_ssh_clients():
    for path in Path("/proc").glob("[0-9]*/comm"):
        try:
            if path.read_text().strip() == "ssh":
                return False
        except FileNotFoundError:
            pass
    return True


def call(args, expected=0, user=False):
    executable = Path(args[0]).name
    if user:
        args = ["runuser", "-u", "dutkit", "--", *args]
    result = subprocess.run(args, env=ENV, capture_output=True, timeout=20)
    if expected is not None and result.returncode != expected:
        raise CommandFailure(executable, result.returncode)
    return result


def cli(*args, expected=0):
    result = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:18765",
                   "--token-file", "/fixture/alice.token", "--output", "json", *args],
                  expected=expected, user=True)
    data = json.loads(result.stdout)
    assert data.get("ok") == (expected == 0)
    return data


def ready():
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        probe = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:18765",
                      "--token-file", "/fixture/alice.token", "--output", "json", "health"],
                     expected=None, user=True)
        if probe.returncode == 0:
            assert json.loads(probe.stdout)["data"]["backend"] == "mock"
            return
        time.sleep(0.2)
    raise RuntimeError("daemon readiness deadline exceeded")


def transport_topology():
    # Logical hosts are distinct, but both addresses deliberately refer to THIS
    # guest. This proves generated service execution, not distributed LAN/NAT.
    return '''schema_version = 1
[[hosts]]
id = "gateway"
roles = ["gateway"]
ssh_address = "127.0.0.1"
ssh_port = 22
user = "fixture_forward"
uid = 10002
[[hosts]]
id = "compute"
roles = ["compute", "workstation"]
ssh_address = "127.0.0.1"
ssh_port = 22
user = "dutkit"
uid = 10001
[[ssh_access]]
id = "compute-transport"
initiator = "compute"
target = "gateway"
user = "fixture_forward"
key_file = "/home/dutkit/.ssh/vm_transport"
known_hosts_file = "/home/dutkit/.ssh/known_hosts"
[[routes]]
id = "vmlan"
mode = "lan"
gateway = "gateway"
compute = "compute"
workstation = "compute"
mcp_port = 18765
agent_port = 28765
machine_access = "compute-transport"
'''


def manual_gateway_unit():
    # Explicit reviewed forwarding authority, not a wildcard Host-policy bypass.
    return ("[Unit]\nDescription=DutKit manual mock acceptance fixture\n[Service]\n"
            "Type=simple\nUser=dutkit\nGroup=dutkit\nUMask=0077\nRestart=no\n"
            "ExecStart=/fixture/dutkitd serve --config /fixture/lab.toml "
            "--credentials /fixture/credentials.json --mock-fixtures /fixture/fixtures.json "
            "--runtime-dir /fixture/runtime --listen-port 18765 --allow-host 127.0.0.1:28765\n")


def generated_file(plan, path):
    matches = [file for file in plan["files"] if file["path"] == path]
    assert len(matches) == 1, "exact generated file missing or ambiguous"
    return matches[0]["contents"].encode("utf-8")


def stop_generated_transport():
    call(["systemctl", "stop", TRANSPORT_UNIT], expected=None)


def transport_error_categories(data):
    # Never export journal text, account/key identity, tokens or SSH key material.
    return [text for text in ("Permission denied", "Host key verification failed",
            "Bad owner or permissions", "Address already in use", "Could not resolve hostname",
            "Failed at step", "UNPROTECTED PRIVATE KEY FILE", "Connection refused",
            "account is locked", "bad ownership or modes", "not listed in AllowUsers",
            "Accepted publickey", "Server listening", "Failed to set up mount namespacing",
            "administratively prohibited", "Connection closed", "Failed to", "No such file or directory",
            "Bad configuration option", "not allowed", "authentication failure",
            "No journal files were found", "-- No entries --")
            if text.encode() in data]


def validate_machine_exec_denial(result):
    # OpenSSH may label MaxSessions=0 as either CONNECT_FAILED or
    # ADMINISTRATIVELY_PROHIBITED. Require channel rejection, not failed auth.
    assert result.returncode == 255 and result.stdout == b""
    assert b"channel 0: open failed:" in result.stderr


def forwarded_cli(command, expected=0):
    result = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:28765",
                   "--token-file", "/fixture/alice.token", "--timeout", "2",
                   "--output", "json", command], expected=expected, user=True)
    if expected:
        assert result.stdout == b""
        return None
    data = json.loads(result.stdout)
    assert data["ok"] is True
    return data["data"]


def wait_forwarded(report):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        result = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:28765",
                       "--token-file", "/fixture/alice.token", "--timeout", "1",
                       "--output", "json", "health"], expected=None, user=True)
        report["last_forwarded_exit_code"] = result.returncode
        try:
            error = json.loads(result.stdout).get("error", {}).get("code")
            report["last_forwarded_error"] = error if error in (
                "UNAVAILABLE", "TIMEOUT", "UNAUTHORIZED", "FORBIDDEN", "INVALID_ARGUMENT") else None
        except (ValueError, AttributeError):
            report["last_forwarded_error"] = None
        if result.returncode == 0:
            assert json.loads(result.stdout)["data"]["backend"] == "mock"
            return
        time.sleep(0.2)
    raise RuntimeError("generated transport readiness deadline exceeded")


def generated_transport(report):
    report["phase"] = "generated-systemd-transport"
    topology = FIXTURE / "transport.toml"
    topology.write_text(transport_topology())
    topology.chmod(0o600)
    call(["chown", "10001:10001", str(topology)])
    compute = cli("setup", "--plan", "--topology", str(topology), "--host", "compute")["data"]
    gateway = cli("setup", "--plan", "--topology", str(topology), "--host", "gateway")["data"]
    unit_bytes = generated_file(compute, "systemd/" + TRANSPORT_UNIT)
    policy_bytes = generated_file(gateway, "sshd/dutkit-vmlan-compute-transport.conf")
    assert b"User=dutkit\n" in unit_bytes and b"ExecStart=/usr/bin/ssh " in unit_bytes
    assert b"127.0.0.1:28765:127.0.0.1:18765" in unit_bytes
    assert b"HostKeyAlias=127.0.0.1" in unit_bytes
    assert b"MaxSessions 0\n" in policy_bytes and b"PermitOpen 127.0.0.1:18765\n" in policy_bytes
    report["phase"] = "generated-transport-private-credentials"
    call(["groupadd", "--gid", "10002", "fixture_forward"])
    call(["useradd", "--uid", "10002", "--gid", "10002", "--create-home",
          "--password", "*", "--shell", "/usr/sbin/nologin", "fixture_forward"])
    call(["install", "-d", "-m", "0700", "-o", "10001", "-g", "10001", "/home/dutkit/.ssh"])
    call(["install", "-d", "-m", "0700", "-o", "10002", "-g", "10002", "/home/fixture_forward/.ssh"])
    call(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "synthetic-guest-transport",
          "-f", "/home/dutkit/.ssh/vm_transport"], user=True)
    public = Path("/home/dutkit/.ssh/vm_transport.pub").read_bytes()
    Path("/home/fixture_forward/.ssh/authorized_keys").write_bytes(public)
    call(["chown", "10002:10002", "/home/fixture_forward/.ssh/authorized_keys"])
    known = Path("/home/dutkit/.ssh/known_hosts")
    known.write_bytes(b"127.0.0.1 " + Path("/etc/ssh/ssh_host_ed25519_key.pub").read_bytes())
    call(["chown", "10001:10001", str(known)])
    config = Path("/etc/ssh/sshd_config.d/00-fixture.conf")
    original_config = config.read_text()
    assert "AllowUsers root\n" in original_config
    config.write_text(original_config.replace("AllowUsers root\n", "AllowUsers root fixture_forward\n"))
    policy_path = Path("/etc/ssh/sshd_config.d/50-dutkit-vmlan.conf")
    unit_path = Path("/etc/systemd/system") / TRANSPORT_UNIT
    assert not policy_path.exists() and not unit_path.exists()
    policy_path.write_bytes(policy_bytes)
    policy_path.chmod(0o644)
    unit_path.write_bytes(unit_bytes)
    unit_path.chmod(0o644)
    assert unit_path.read_bytes() == unit_bytes and policy_path.read_bytes() == policy_bytes
    try:
        report["phase"] = "generated-transport-policy-validation"
        call(["/usr/sbin/sshd", "-t", "-f", "/etc/ssh/sshd_config"])
        call(["systemctl", "reload", "ssh.service"])
        call(["systemctl", "daemon-reload"])
        report["phase"] = "generated-transport-start-and-forwarded-MCP"
        call(["systemctl", "start", TRANSPORT_UNIT])
        wait_forwarded(report)
        transport_pid = call(["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]).stdout.decode().strip()
        assert Path("/proc/" + transport_pid + "/status").read_text().split("Uid:\t")[1].split()[0] == "10001"
        connected = forwarded_cli("connect")
        assert connected["mcp_compatible"] is True and connected["profile_written"] is False
        assert forwarded_cli("status")["backend"] == "mock"
        report["phase"] = "generated-transport-machine-exec-denial"
        denied = call(["ssh", "-F", "/dev/null", "-T", "-i", "/home/dutkit/.ssh/vm_transport",
                       "-o", "UserKnownHostsFile=/home/dutkit/.ssh/known_hosts",
                       "-o", "GlobalKnownHostsFile=/dev/null", "-o", "StrictHostKeyChecking=yes",
                       "-o", "HostKeyAlias=127.0.0.1", "-o", "IdentitiesOnly=yes",
                       "-o", "IdentityAgent=none", "-o", "BatchMode=yes", "-o", "ConnectTimeout=3",
                       "fixture_forward@127.0.0.1", "true"], expected=255, user=True)
        report["machine_exec_exit_code"] = denied.returncode
        report["machine_exec_channel_rejected"] = b"channel 0: open failed:" in denied.stderr
        report["machine_exec_stdout_empty"] = denied.stdout == b""
        validate_machine_exec_denial(denied)
        report["phase"] = "generated-transport-loopback-listener"
        listeners = call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout.decode().splitlines()
        assert len(listeners) == 1 and listeners[0].split()[3] == "127.0.0.1:28765"
        report["phase"] = "generated-transport-active-doctor"
        active = cli("doctor", "--local", "--topology", str(topology), "--host", "compute")["data"]
        assert [check["status"] for check in active["checks"] if check["id"] == "local_service"] == ["pass"]
        assert call(["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]).stdout.decode().strip() == transport_pid
        report["phase"] = "generated-transport-stop-and-inactive-doctor"
        stop_generated_transport()
        forwarded_cli("connect", expected=5)
        stopped = cli("doctor", "--local", "--topology", str(topology), "--host", "compute")["data"]
        assert [check["status"] for check in stopped["checks"] if check["id"] == "local_service"] == ["warn"]
        assert call(["systemctl", "is-active", TRANSPORT_UNIT], expected=None).stdout == b"inactive\n"
        assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == b""
        assert cli("health")["data"]["backend"] == "mock"
        report["phase"] = "generated-transport-manual-restart"
        call(["systemctl", "start", TRANSPORT_UNIT])
        wait_forwarded(report)
        assert forwarded_cli("connect")["mcp_compatible"] is True
        assert unit_path.read_bytes() == unit_bytes and policy_path.read_bytes() == policy_bytes
        report["generated_transport"] = {
            "scope": "same-guest-loopback-logical-LAN-manual-install",
            "unit_sha256": hashlib.sha256(unit_bytes).hexdigest(),
            "sshd_policy_sha256": hashlib.sha256(policy_bytes).hexdigest(),
            "byte_exact_generated_files": True, "local_service_active": "pass",
            "local_service_stopped": "warn", "forwarded_connect_status": True,
            "ssh_client_uid": 10001, "machine_exec_denied": True, "manual_restart_recovered": True,
            "product_installer_verified": False}
        report["checks"].append("actual-byte-exact-generated-systemd-SSH-transport-start-stop-restart")
    except Exception:
        state = call(["systemctl", "show", "-p", "ActiveState", "-p", "SubState", "-p", "Result",
                      "-p", "ExecMainStatus", TRANSPORT_UNIT], expected=None).stdout.decode()
        report["transport_states"] = [line for line in state.splitlines() if line in (
            "ActiveState=active", "ActiveState=failed", "ActiveState=activating", "ActiveState=inactive",
            "SubState=running", "SubState=auto-restart", "SubState=failed", "SubState=dead",
            "Result=success", "Result=exit-code", "Result=resources", "Result=timeout",
            "ExecMainStatus=0", "ExecMainStatus=255", "ExecMainStatus=217", "ExecMainStatus=226")]
        report["forwarded_listener_present"] = bool(call(
            ["ss", "-H", "-ltn", "sport", "=", ":28765"], expected=None).stdout)
        for label, unit in (("transport_errors", TRANSPORT_UNIT), ("sshd_events", "ssh.service")):
            journal = call(["journalctl", "-u", unit, "--no-pager", "-o", "cat", "-n", "30"], expected=None)
            report[label] = transport_error_categories(journal.stdout + journal.stderr)
        raise
    finally:
        stop_generated_transport()


def main():
    require_guest(sys.argv[1] if len(sys.argv) == 2 else "")
    os.umask(0o077)
    report = {"ok": False, "phase": "guest-identity", "checks": []}
    installed = False
    try:
        assert Path("/etc/debian_version").read_text().strip().split(".")[0] == "13"
        assert Path("/proc/1/comm").read_text().strip() == "systemd"
        report["uname"] = call(["uname", "-srmo"]).stdout.decode().strip()
        report["systemd"] = call(["systemctl", "--version"]).stdout.decode().splitlines()[0]
        report["checks"].append("actual-Debian13-systemd-PID1")
        report["phase"] = "manual-fixture-install"
        call(["groupadd", "--gid", "10001", "dutkit"])
        call(["useradd", "--uid", "10001", "--gid", "10001", "--no-create-home",
              "--shell", "/usr/sbin/nologin", "dutkit"])
        call(["chown", "-R", "10001:10001", "/fixture"])
        FIXTURE.chmod(0o700)
        for binary in ("dutkit", "dutkitd"):
            (FIXTURE / binary).chmod(0o700)
        (FIXTURE / "runtime").mkdir(mode=0o700)
        call(["chown", "10001:10001", "/fixture/runtime"])
        fixtures = {"schema_version": 1, "devices": [{"device_id": "bench-uart-01",
                    "identity": "synthetic-uart", "bytes": [0, 255, 194, 163, 10],
                    "test_profiles": ["mock-loopback-v1"]}]}
        (FIXTURE / "fixtures.json").write_text(json.dumps(fixtures))
        call(["chown", "10001:10001", "/fixture/fixtures.json"])
        for name in ("lab.toml", "fixtures.json"):
            (FIXTURE / name).chmod(0o600)
        call(["/fixture/dutkitd", "credentials", "init", "--store", "/fixture/credentials.json"], user=True)
        call(["/fixture/dutkitd", "credentials", "issue", "--store", "/fixture/credentials.json",
              "--credential-id", "alice-key", "--principal", "alice", "--role", "tester",
              "--token-file", "/fixture/alice.token"], user=True)
        unit = manual_gateway_unit()
        Path("/etc/systemd/system/" + UNIT).write_text(unit)
        installed = True
        call(["systemctl", "daemon-reload"])
        call(["systemctl", "start", UNIT])
        ready()
        assert call(["systemctl", "is-active", UNIT]).stdout.strip() == b"active"
        pid = call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.decode().strip()
        assert Path("/proc/" + pid + "/status").read_text().split("Uid:\t")[1].split()[0] == "10001"
        listeners = call(["ss", "-H", "-ltn", "sport", "=", ":18765"]).stdout.decode().splitlines()
        assert len(listeners) == 1 and listeners[0].split()[3] == "127.0.0.1:18765"
        report["checks"].append("manual-unit-start-and-unprivileged-daemon-UID10001")
        report["checks"].append("actual-guest-listener-loopback-only")
        help_text = call(["/fixture/dutkit", "--help"]).stdout.decode()
        diagnostics_supported = command_supported(help_text, "status")
        report["diagnostic_commands"] = "not-tested-baseline-release"
        if diagnostics_supported:
            cli("init", "--topology", "/fixture/topology.toml")
            connected = cli("connect")["data"]
            assert connected["mcp_compatible"] is True
            assert connected["profile_written"] is False and connected["hardware_verified"] is False
            status = cli("status")["data"]
            assert status["backend"] == "mock" and status["hardware_verified"] is False
            assert status["transport_service_verified"] is False and status["atomic_snapshot"] is False
            doctor = cli("doctor", "--gateway", "--topology", "/fixture/topology.toml",
                         "--host", "compute")["data"]
            assert doctor["operational_health_verified"] is False
            assert doctor["scope"] == "plan_and_gateway_diagnostics"
            assert doctor["profile_written"] is False
            assert call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.decode().strip() == pid
            report["checks"].append("actual-connect-MCP-status-doctor-read-only-limited-health")
        report["phase"] = "actual-product-CLI"
        assert len(cli("devices", "list")["data"]) == 1
        lease = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
        logs = cli("uart", "logs", "bench-uart-01", "--lease", lease)["data"]
        assert logs["untrusted"] is True
        assert base64.b64decode(logs["data_base64"], validate=True) == bytes([0, 255, 194, 163, 10])
        exchange = ["uart", "test-exchange", "bench-uart-01", "--lease-id", lease,
                    "--profile", "mock-loopback-v1", "--idempotency-key", "vm-one-shot"]
        job = cli(*exchange)["data"]["job_id"]
        assert cli(*exchange)["data"]["job_id"] == job
        deadline = time.monotonic() + 10
        while cli("jobs", "status", job)["data"]["state"] != "succeeded":
            if time.monotonic() >= deadline:
                raise RuntimeError("job deadline exceeded")
            time.sleep(0.1)
        cli("lease", "release", lease)
        successor = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
        assert cli("uart", "logs", "bench-uart-01", "--lease", successor)["data"]["data_base64"] == ""
        report["checks"].append("actual-health-inventory-acquire-binary-logs-release-exchange")
        report["phase"] = "stop-and-restart"
        call(["systemctl", "stop", UNIT])
        assert call(["systemctl", "is-active", UNIT], expected=None).returncode != 0
        assert call(["ss", "-H", "-ltn", "sport", "=", ":18765"]).stdout == b""
        failed = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:18765", "--token-file",
                       "/fixture/alice.token", "--output", "json", "health"], expected=None, user=True)
        assert failed.returncode != 0
        # Baseline release predates status/doctor diagnostics: never invent coverage.
        if diagnostics_supported:
            for arguments in (["connect"], ["status"], ["doctor", "--gateway", "--topology",
                                          "/fixture/topology.toml", "--host", "compute"]):
                result = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:18765",
                               "--token-file", "/fixture/alice.token", "--timeout", "2",
                               "--output", "json", *arguments], expected=5, user=True)
                assert result.stdout == b""
            report["diagnostic_commands"] = "connect-status-doctor-running-positive-stopped-negative"
            doctor_help = call(["/fixture/dutkit", "doctor", "--help"]).stdout.decode()
            report["local_doctor"] = "not-supported-by-frozen-release"
            if "--local" in doctor_help:
                unit = Path("/etc/systemd/system/dutkit-lab-compute-transport.service")
                assert not unit.exists() and not unit.is_symlink() and no_ssh_clients()
                tmux_before = call(["dpkg-query", "-W", "-f=${db:Status-Status}\\n", "tmux"], expected=None)
                local = cli("doctor", "--local", "--topology", "/fixture/topology.toml",
                            "--host", "compute")["data"]
                report["local_doctor_checks"] = validate_local_doctor(local)
                combined = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:18765",
                                 "--token-file", "/fixture/alice.token", "--timeout", "2",
                                 "--output", "json", "doctor", "--gateway", "--local",
                                 "--topology", "/fixture/topology.toml", "--host", "compute"],
                                expected=5, user=True)
                assert combined.stdout == b""
                tmux_after = call(["dpkg-query", "-W", "-f=${db:Status-Status}\\n", "tmux"], expected=None)
                assert (tmux_after.returncode, tmux_after.stdout) == (tmux_before.returncode, tmux_before.stdout)
                assert not unit.exists() and not unit.is_symlink() and no_ssh_clients()
                assert call(["systemctl", "is-active", UNIT], expected=None).returncode != 0
                assert call(["ss", "-H", "-ltn", "sport", "=", ":18765"]).stdout == b""
                report["local_doctor"] = "current-Debian13-missing-tmux-unknown-unit-no-autostart"
                report["checks"].append("explicit-current-guest-local-doctor-no-installs-SSH-or-autostart")
        assert call(["systemctl", "is-active", UNIT], expected=None).returncode != 0
        call(["systemctl", "start", UNIT])
        ready()
        assert cli("lease", "renew", successor, expected=4)["error"]["code"] == "LEASE_EXPIRED"
        assert cli(*exchange)["data"]["job_id"] == job
        assert cli("jobs", "status", job)["data"]["state"] == "succeeded"
        fresh = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
        assert cli("uart", "logs", "bench-uart-01", "--lease", fresh,
                   "--cursor", logs["next_cursor"], expected=2)["error"]["code"] == "INVALID_ARGUMENT"
        cli("lease", "release", fresh)
        report["checks"].append("stop-no-autostart-restart-invalidates-lease-cursor-durable-job-key")
        generated_transport(report)
        report["phase"] = "fail-closed-startup"
        call(["systemctl", "stop", UNIT])
        original = (FIXTURE / "lab.toml").read_bytes()
        (FIXTURE / "lab.toml").write_bytes(b"not valid TOML !!!!")
        call(["systemctl", "start", UNIT], expected=None)
        assert_failed()
        assert (FIXTURE / "lab.toml").read_bytes() == b"not valid TOML !!!!"
        (FIXTURE / "lab.toml").write_bytes(original)
        (FIXTURE / "credentials.json").chmod(0o644)
        call(["systemctl", "reset-failed", UNIT])
        call(["systemctl", "start", UNIT], expected=None)
        assert_failed()
        assert (FIXTURE / "credentials.json").stat().st_mode & 0o777 == 0o644
        report["checks"].append("invalid-config-and-unsafe-credential-mode-fail-without-auto-repair")
        journal = call(["journalctl", "-u", UNIT, "--no-pager", "-o", "cat"]).stdout
        token = (FIXTURE / "alice.token").read_bytes().strip()
        assert token and token not in journal
        assert base64.b64encode(bytes([0, 255, 194, 163, 10])) not in journal
        assert bytes([0, 255, 194, 163, 10]) not in journal
        report["checks"].append("daemon-journal-no-token-or-synthetic-UART-payload")
        report["binary_sha256"] = {name: hashlib.sha256((FIXTURE / name).read_bytes()).hexdigest()
                                    for name in ("dutkit", "dutkitd")}
        report["ok"] = True
        report["phase"] = "complete"
    except Exception as error:
        report["error"] = type(error).__name__ + ": guest assertion failed (private values suppressed)"
        if isinstance(error, CommandFailure):
            report["command_failure"] = {"executable": error.executable, "exit_code": error.status}
    finally:
        if installed:
            call(["systemctl", "stop", UNIT], expected=None)
    print(json.dumps(report))


def assert_failed():
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if call(["systemctl", "is-failed", UNIT], expected=None).stdout.strip() == b"failed":
            return
        time.sleep(0.1)
    raise RuntimeError("expected fail-closed systemd service failure")


if __name__ == "__main__":
    main()
