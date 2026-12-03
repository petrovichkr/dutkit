#!/usr/bin/env python3
"""Runs only as root INSIDE the disposable Debian guest, never on the host."""
import base64
from contextlib import contextmanager
import hashlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import time

UNIT = "dutkit-fixture.service"
TRANSPORT_UNIT = "dutkit-vmlan-compute-transport.service"
FIXTURE_PACKAGE_NAMES = ("gcc-14-base", "libc6", "libcap2", "libevent-core-2.1-7t64",
                         "libgcc-s1", "libjemalloc2", "libstdc++6", "libsystemd0", "libtinfo6", "tmux")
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


def cli(*args, expected=0, token_file="/fixture/alice.token", port=18765):
    result = call(["/fixture/dutkit", "--endpoint", f"http://127.0.0.1:{port}",
                   "--token-file", token_file, "--output", "json", *args],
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


def transport_topology(compute_only=False):
    # Logical hosts are distinct, but both addresses deliberately refer to THIS
    # guest. This proves generated service execution, not distributed LAN/NAT.
    topology = '''schema_version = 1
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
    if not compute_only:
        return topology
    extra = '''[[hosts]]
id = "workstation"
roles = ["workstation"]
ssh_address = "127.0.0.1"
ssh_port = 22
user = "fixture_engineer"
uid = 10003
[[ssh_access]]
id = "engineer-compute"
initiator = "workstation"
target = "compute"
user = "fixture_engineer"
key_file = "/home/fixture_engineer/.ssh/interactive"
known_hosts_file = "/home/fixture_engineer/.ssh/known_hosts"
'''
    return (topology.replace('roles = ["compute", "workstation"]', 'roles = ["compute"]')
            .replace('workstation = "compute"', 'workstation = "workstation"')
            .replace("[[routes]]\n", extra + "[[routes]]\n")
            + 'engineer_access = "engineer-compute"\n')


def manual_gateway_unit(forwarded=True):
    # Explicit reviewed forwarding authority, not a wildcard Host-policy bypass.
    return ("[Unit]\nDescription=DutKit manual mock acceptance fixture\n[Service]\n"
            "Type=simple\nUser=dutkit\nGroup=dutkit\nUMask=0077\nRestart=no\n"
            "ExecStart=/fixture/dutkitd serve --config /fixture/lab.toml "
            "--credentials /fixture/credentials.json --mock-fixtures /fixture/fixtures.json "
            "--runtime-dir /fixture/runtime --listen-port 18765"
            + (" --allow-host 127.0.0.1:28765" if forwarded else "") + "\n")


def provision_mock_gateway():
    runtime = FIXTURE / "runtime"
    runtime.mkdir(mode=0o700)
    call(["chown", "10001:10001", str(runtime)])
    fixtures = {"schema_version": 1, "devices": [{"device_id": "bench-uart-01",
                "identity": "synthetic-uart", "bytes": [0, 255, 194, 163, 10],
                "test_profiles": ["mock-loopback-v1"]}]}
    (FIXTURE / "fixtures.json").write_text(json.dumps(fixtures))
    for name in ("lab.toml", "fixtures.json"):
        call(["chown", "10001:10001", str(FIXTURE / name)])
        (FIXTURE / name).chmod(0o600)
    call(["/fixture/dutkitd", "credentials", "init", "--store", "/fixture/credentials.json"], user=True)
    call(["/fixture/dutkitd", "credentials", "issue", "--store", "/fixture/credentials.json",
          "--credential-id", "alice-key", "--principal", "alice", "--role", "tester",
          "--token-file", "/fixture/alice.token"], user=True)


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


def forwarded_cli(command, expected=0, port=28765):
    result = call(["/fixture/dutkit", "--endpoint", f"http://127.0.0.1:{port}",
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
    product_setup = os_setup_supported(call(["/fixture/dutkit", "setup", "--help"]).stdout.decode())
    topology = FIXTURE / "transport.toml"
    topology.write_text(transport_topology(compute_only=product_setup))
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
    call(["install", "-d", "-m", "0700", "-o", "10001", "-g", "10001", "/home/dutkit", "/home/dutkit/.ssh"])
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
    if not product_setup:
        unit_path.write_bytes(unit_bytes)
        unit_path.chmod(0o644)
        report["os_setup"] = {"verified": False, "reason": "unsupported-frozen-release",
                              "manual_transport_fixture": True}
        assert unit_path.read_bytes() == unit_bytes
    assert policy_path.read_bytes() == policy_bytes
    try:
        if product_setup:
            install_fixture_packages(report)
        report["phase"] = "generated-transport-policy-validation"
        call(["/usr/sbin/sshd", "-t", "-f", "/etc/ssh/sshd_config"])
        call(["systemctl", "reload", "ssh.service"])
        call(["systemctl", "daemon-reload"])
        report["phase"] = "generated-transport-start-and-forwarded-MCP"
        if product_setup:
            product_os_setup(report, topology, unit_bytes, unit_path)
        else:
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
            "scope": ("same-guest-loopback-product-compute-apply" if product_setup
                      else "same-guest-loopback-logical-LAN-manual-install"),
            "unit_sha256": hashlib.sha256(unit_bytes).hexdigest(),
            "sshd_policy_sha256": hashlib.sha256(policy_bytes).hexdigest(),
            "byte_exact_generated_files": True, "local_service_active": "pass",
            "local_service_stopped": "warn", "forwarded_connect_status": True,
            "ssh_client_uid": 10001, "machine_exec_denied": True, "manual_restart_recovered": True,
            "product_compute_apply_verified": product_setup, "full_os_installer_verified": False}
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


def component_logs_arguments(topology, component="transport", limit=20, extra=()):
    return ["/fixture/dutkit", "--output", "json", "logs", "--component", component,
            "--topology", str(topology), "--host", "compute", "--limit", str(limit), *extra]


def validate_component_logs(data):
    flags = {"local_machine_only": True, "remote_host_verified": False,
             "installed_ownership_verified": False, "os_journal_permissions_used": True,
             "raw_messages_included": False, "services_changed": False, "untrusted": True,
             "no_transport_units": False, "visible_entries_only": True, "history_complete": False}
    assert isinstance(data, dict)
    assert set(data) == set(flags) | {"scope", "component", "units", "limit", "entries", "diagnostics_suppressed"}
    assert data["scope"] == "local_transport_journal_metadata" and data["component"] == "transport"
    assert all(data[name] is value for name, value in flags.items())
    assert data["units"] == [TRANSPORT_UNIT] and type(data["limit"]) is int and data["limit"] == 20
    assert type(data["diagnostics_suppressed"]) is bool
    assert isinstance(data["entries"], list) and len(data["entries"]) <= 20
    events = {"unit_starting", "unit_started", "unit_stopping", "unit_stopped", "unit_failed", "message_suppressed"}
    for entry in data["entries"]:
        assert isinstance(entry, dict) and set(entry) == {"unit", "realtime_us", "priority", "event"}
        assert entry["unit"] == TRANSPORT_UNIT and entry["event"] in events
        assert type(entry["realtime_us"]) is int and 0 < entry["realtime_us"] <= 2 ** 64 - 1
        assert entry["priority"] is None or (type(entry["priority"]) is int and 0 <= entry["priority"] <= 7)
    return {"entry_count": len(data["entries"]), "events": sorted({entry["event"] for entry in data["entries"]}),
            "units": data["units"], "visible_entries_only": True, "history_complete": False,
            "raw_messages_included": False, "services_changed": False,
            "diagnostics_suppressed": data["diagnostics_suppressed"]}


def query_component_logs(topology, user=False):
    result = call(component_logs_arguments(topology), user=user)
    envelope = json.loads(result.stdout)
    assert set(envelope) == {"ok", "data"} and envelope["ok"] is True
    validate_component_logs(envelope["data"])
    return envelope["data"]


def component_logs_state():
    states = tuple(call(["systemctl", "show", "-p", "ActiveState", "-p", "SubState", "-p", "MainPID", unit]).stdout
                   for unit in (UNIT, TRANSPORT_UNIT))
    assert all(b"ActiveState=inactive\n" in state and b"MainPID=0\n" in state for state in states)
    listeners = tuple(call(["ss", "-H", "-ltn", "sport", "=", ":" + port]).stdout for port in ("18765", "28765"))
    assert listeners == (b"", b"")
    return states, listeners


def component_logs_fingerprints(paths):
    # Compare source bytes/ownership/mode/mtime, never export paths or digests.
    result = []
    for path in paths:
        metadata = path.stat()
        result.append((hashlib.sha256(path.read_bytes()).digest(), metadata.st_uid, metadata.st_gid,
                       metadata.st_mode, metadata.st_mtime_ns))
    return result


def component_logs_acceptance(report, help_text):
    report["phase"] = "product-component-logs"
    if not command_supported(help_text, "logs"):
        report["component_logs"] = {"verified": False, "reason": "unsupported-frozen-release"}
        raise RuntimeError("component logs requires a new frozen release")
    # Private copies belong to the invoking UID; selected logical host ownership
    # is not substituted for current-machine journal permissions.
    source = FIXTURE / "transport.toml"
    private = Path("/root/dutkit-vm-logs")
    private.mkdir(mode=0o700)
    root_topology = private / "transport.toml"
    root_topology.write_bytes(source.read_bytes())
    root_topology.chmod(0o600)
    user_topology = Path("/home/dutkit/transport-logs.toml")
    assert not user_topology.exists()
    user_topology.write_bytes(source.read_bytes())
    user_topology.chmod(0o600)
    call(["chown", "10001:10001", str(user_topology)])
    paths = (source, root_topology, user_topology, Path("/etc/systemd/system") / TRANSPORT_UNIT,
             Path("/etc/ssh/sshd_config.d/50-dutkit-vmlan.conf"))
    fingerprints = component_logs_fingerprints(paths)
    state = component_logs_state()
    groups = call(["id", "-Gn", "dutkit"]).stdout
    assert not {b"adm", b"systemd-journal"}.intersection(groups.split())
    root = validate_component_logs(query_component_logs(root_topology))
    assert root["entry_count"] > 0 and set(root["events"]) & {
        "unit_starting", "unit_started", "unit_stopping", "unit_stopped"}
    # Local logs must not try to read these unrelated gateway credentials or
    # contact the deliberately absent endpoint, even when global flags exist.
    missing_token = private / "missing.token"
    assert not missing_token.exists()
    ignored = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:1",
                    "--token-file", str(missing_token), *component_logs_arguments(root_topology)[1:]])
    ignored_data = json.loads(ignored.stdout)
    assert ignored_data["ok"] is True
    validate_component_logs(ignored_data["data"])
    negative = [component_logs_arguments(root_topology, component="gateway"),
                component_logs_arguments(root_topology, component="hardware"),
                component_logs_arguments(root_topology, extra=("--unit", "arbitrary.service")),
                component_logs_arguments(root_topology, extra=("--follow",)),
                component_logs_arguments(root_topology, limit=0),
                component_logs_arguments(root_topology, limit=201)]
    for args in negative:
        call(args, expected=2)
    unprivileged = call(component_logs_arguments(user_topology), expected=None, user=True)
    if unprivileged.returncode == 0:
        envelope = json.loads(unprivileged.stdout)
        assert set(envelope) == {"ok", "data"} and envelope["ok"] is True
        user_view = validate_component_logs(envelope["data"])
        user_view["result"] = "visible-metadata" if user_view["entry_count"] else "empty-os-view"
    else:
        assert unprivileged.returncode == 2
        assert json.loads(unprivileged.stdout) == {"ok": False, "error": {
            "code": "INVALID_ARGUMENT", "message": "local component journal unavailable, unsafe, unsupported or invalid",
            "retryable": False}}
        user_view = {"result": "static-unavailable", "history_complete": False}
    assert call(["id", "-Gn", "dutkit"]).stdout == groups
    assert component_logs_state() == state
    assert component_logs_fingerprints(paths) == fingerprints
    report["component_logs"] = {"verified": True, "root": root, "unprivileged": user_view,
                                "invalid_inputs_rejected": len(negative), "global_gateway_flags_ignored": True,
                                "source_files_unchanged": True, "services_and_listeners_unchanged": True,
                                "os_groups_unchanged": True, "raw_messages_exported": False}
    report["checks"].append("actual-product-transport-logs-metadata-stopped-no-autostart")


def displayed_setup_digest(terminal):
    import re
    prompt = b"Type the exact 64-character plan_digest to approve, or anything else to reject:"
    if prompt not in terminal:
        return None
    digests = []
    for line in terminal.splitlines():
        try:
            value = json.loads(line)
        except ValueError:
            continue
        if not isinstance(value, dict):
            continue
        plan = value.get("data", value)
        if isinstance(plan, dict) and "plan_digest" in plan:
            digest = plan["plan_digest"]
            if not isinstance(digest, str) or re.fullmatch("[0-9a-f]{64}", digest) is None:
                raise ValueError("invalid displayed setup digest")
            digests.append(digest)
    if len(digests) != 1:
        raise ValueError("missing or ambiguous displayed setup digest")
    return digests[0]


def setup_pty(args, approve, timeout=20, before_answer=None, interruption=None, uid=None):
    import errno
    import pty
    import selectors
    import signal
    import termios
    from types import SimpleNamespace
    master, slave = pty.openpty()
    process = None
    selector = selectors.DefaultSelector()
    streams = {"terminal": bytearray(), "stdout": bytearray()}
    answered = False
    sent = False
    try:
        attributes = termios.tcgetattr(slave)
        attributes[3] &= ~termios.ECHO
        termios.tcsetattr(slave, termios.TCSANOW, attributes)
        process = subprocess.Popen(args, stdin=slave, stderr=slave, stdout=subprocess.PIPE,
                                   env=ENV, start_new_session=True,
                                   **({} if uid is None else {"user": uid, "group": uid, "extra_groups": []}))
        os.close(slave)
        slave = None
        selector.register(master, selectors.EVENT_READ, "terminal")
        selector.register(process.stdout, selectors.EVENT_READ, "stdout")
        deadline = time.monotonic() + (35 if interruption else min(timeout, 20))
        while selector.get_map():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise RuntimeError("setup PTY deadline exceeded; mutation not replayed")
            for key, _ in selector.select(min(0.1, remaining)):
                try:
                    chunk = os.read(key.fd, 4096)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
                    chunk = b""
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                streams[key.data].extend(chunk)
                if len(streams[key.data]) > 65536:
                    raise RuntimeError("setup PTY output exceeded bound; mutation not replayed")
                if key.data == "terminal" and not answered:
                    digest = displayed_setup_digest(bytes(streams["terminal"]))
                    if digest is not None:
                        if before_answer is not None:
                            before_answer()
                        worker = arm_uninstall_interruption(process.pid) if interruption else None
                        os.write(master, (digest if approve else "DECLINE").encode() + b"\n")
                        answered = True
                        sent = approve
                        if worker is not None:
                            interrupt_uninstall(process.pid, worker, *interruption)
        code = process.wait(timeout=max(0.001, deadline - time.monotonic()))
        return SimpleNamespace(returncode=code, stdout=bytes(streams["stdout"]), approval_sent=sent)
    finally:
        if process is not None:
            if process.poll() is None:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.wait(timeout=5)
            if process.stdout is not None:
                process.stdout.close()
        selector.close()
        os.close(master)
        if slave is not None:
            os.close(slave)


def uninstall_tracer():
    import ctypes
    import errno
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.argtypes = [ctypes.c_ulong, ctypes.c_ulong, ctypes.c_void_p, ctypes.c_void_p]
    libc.ptrace.restype = ctypes.c_long
    def trace(request, worker, address=0, data=0):
        result = libc.ptrace(request, worker, address, data)
        if result < 0:
            failure = ctypes.get_errno()
            raise OSError(failure or errno.EIO, "guest uninstall trace failed")
        return result

    return trace


def arm_uninstall_interruption(process):
    require_guest(sys.argv[1] if len(sys.argv) == 2 else "")
    assert os.uname().machine == "x86_64"
    # Tokio's blocking worker printed the prompt and is about to read fd 0.
    # Attach only to that child thread, never to the manager or the service.
    deadline = time.monotonic() + 2
    while time.monotonic() < deadline:
        readers = []
        for task in Path(f"/proc/{process}/task").iterdir():
            try:
                status = (task / "syscall").read_text().split()
            except FileNotFoundError:
                continue
            if status[:2] == ["0", "0x0"]:
                readers.append(int(task.name))
        if len(readers) == 1:
            worker = readers[0]
            break
        time.sleep(0.005)
    else:
        raise RuntimeError("no unique approval reader in guest uninstall child")
    trace = uninstall_tracer()
    trace(0x4206, worker, data=0x100001)  # SEIZE, EXITKILL | TRACESYSGOOD
    trace(0x4207, worker)  # INTERRUPT
    assert os.WIFSTOPPED(os.waitpid(worker, 0x40000000)[1])  # __WALL
    trace(24, worker)  # SYSCALL
    return worker


def interrupt_uninstall(process, worker, journal, checkpoint, syscall):
    import ctypes
    import signal
    import struct

    def deadline(_signal, _frame):
        raise TimeoutError("guest uninstall checkpoint not reached")

    old_handler = signal.signal(signal.SIGALRM, deadline)
    signal.setitimer(signal.ITIMER_REAL, 28)
    current = None
    reached = False
    trace = uninstall_tracer()
    info = ctypes.create_string_buffer(128)
    try:
        for _ in range(50_000):
            _, status = os.waitpid(worker, 0x40000000)
            if not os.WIFSTOPPED(status):
                raise RuntimeError(f"uninstall trace ended before {checkpoint}: {status}")
            stopped_by = os.WSTOPSIG(status)
            if stopped_by == signal.SIGCHLD:
                trace(24, worker, data=stopped_by)
                continue
            assert stopped_by == (signal.SIGTRAP | 0x80)
            length = trace(0x420e, worker, len(info), ctypes.addressof(info))
            if length >= 32 and info.raw[0] == 1:  # SYSCALL_INFO_ENTRY
                current = struct.unpack_from("=Q", info, 24)[0]
            elif length >= 33 and info.raw[0] == 2 and current == syscall:  # EXIT
                success = struct.unpack_from("=q", info, 24)[0] == 0
                if success and journal.exists():
                    records = journal.read_bytes().splitlines()
                    matched = checkpoint() if callable(checkpoint) else records[-1:] == [json.dumps(checkpoint).encode()]
                    if matched:
                        os.kill(process, signal.SIGKILL)
                        assert os.WIFSIGNALED(os.waitpid(worker, 0x40000000)[1])
                        reached = True
                        return
            trace(24, worker)
        raise RuntimeError(f"uninstall trace exceeded syscall limit before {checkpoint}")
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, old_handler)
        if not reached:
            # A stopped tracee must be released/reaped before Popen waits for
            # the thread group leader, including on an assertion failure.
            try:
                os.kill(process, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                os.waitpid(worker, 0x40000000)
            except ChildProcessError:
                pass


def install_fixture_packages(report, nonce=None):
    import stat
    require_guest(nonce if nonce is not None else (sys.argv[1] if len(sys.argv) == 2 else ""))
    report["phase"] = "fixture-prerequisite-install"
    root = Path("/root/dutkit-vm-packages")
    directory = root.lstat()
    assert stat.S_ISDIR(directory.st_mode) and directory.st_uid == 0 and directory.st_mode & 0o777 == 0o700
    index_path = root / "index.json"
    index_metadata = index_path.lstat()
    assert stat.S_ISREG(index_metadata.st_mode) and index_metadata.st_nlink == 1 and index_metadata.st_uid == 0
    assert index_metadata.st_mode & 0o777 == 0o600 and index_metadata.st_size <= 16384
    index = json.loads(index_path.read_text())
    assert isinstance(index, list) and len(index) == len(FIXTURE_PACKAGE_NAMES)
    assert sum(item["size_bytes"] for item in index) <= 64 * 1024 ** 2
    assert set(path.name for path in root.iterdir()) == {item["file"] for item in index} | {"index.json"}
    missing = []
    hashes = {}
    seen = set()
    assert call(["dpkg", "--audit"]).stdout == b""
    for item in index:
        assert set(item) == {"file", "sha256", "size_bytes"}
        filename = item["file"]
        parts = filename.split("_")
        assert len(parts) == 3 and parts[0] in FIXTURE_PACKAGE_NAMES and parts[2] == "amd64.deb"
        assert parts[0] not in seen and "/" not in filename
        seen.add(parts[0])
        path = root / filename
        metadata = path.lstat()
        assert stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1 and metadata.st_uid == 0
        assert metadata.st_mode & 0o777 == 0o600 and 0 < metadata.st_size <= 16 * 1024 ** 2
        assert metadata.st_size == item["size_bytes"]
        assert hashlib.sha256(path.read_bytes()).hexdigest() == item["sha256"]
        assert call(["dpkg-deb", "-f", str(path), "Package"]).stdout.strip().decode() == parts[0]
        assert call(["dpkg-deb", "-f", str(path), "Architecture"]).stdout == b"amd64\n"
        hashes[filename] = item["sha256"]
        installed = call(["dpkg-query", "-W", "-f=${db:Status-Status}\\n", parts[0]], expected=None)
        if installed.returncode != 0 or installed.stdout != b"installed\n":
            missing.append(path)
    assert seen == set(FIXTURE_PACKAGE_NAMES)
    if missing:
        call(["dpkg", "--unpack", *map(str, missing)])
        call(["dpkg", "--configure", "--pending"])
    assert call(["dpkg", "--audit"]).stdout == b""
    for name in FIXTURE_PACKAGE_NAMES:
        assert call(["dpkg-query", "-W", "-f=${db:Status-Status}\\n", name]).stdout == b"installed\n"
    assert call(["tmux", "-V"]).stdout.startswith(b"tmux ")
    report["fixture_packages"] = {"downloaded_closure": len(index), "sha256": hashes,
                                  "installed_missing": [path.name.split("_")[0] for path in missing],
                                  "installed_by_test_fixture": True, "product_package_installer": False,
                                  "guest_network_used": False}


def os_setup_supported(help_text):
    import re
    return all(re.search(r"(?m)^\s+--" + flag + r"(?:\s|$)", help_text) is not None
               for flag in ("apply", "local"))


def local_setup_arguments(topology, mode, start=False):
    if mode not in ("plan", "apply") or mode == "plan" and start:
        raise ValueError("invalid test setup mode")
    return (["/fixture/dutkit", "--output", "json", "setup", "--" + mode]
            + (["--local"] if mode == "plan" else [])
            + (["--start"] if start else [])
            + ["--topology", str(topology), "--host", "compute"])


def validate_os_setup_review(data, unit_bytes, applied=False, start=False):
    import re
    flags = {"eligible": True, "application_available": True, "applied": applied,
             "start_requested": start, "enable_on_boot": False, "prerequisites_verified": True,
             "api_mcp_hardware_health_verified": False}
    assert set(data) == set(flags) | {"scope", "schema", "unit", "unit_root", "state_root", "unit_sha256",
                                      "plan_digest", "actions", "noop"}
    assert all(data[name] is value for name, value in flags.items())
    assert data["scope"] == "local_compute_lan_os_setup" and type(data["schema"]) is int and data["schema"] == 1
    assert data["unit"] == TRANSPORT_UNIT and data["unit_root"] == "/etc/systemd/system"
    assert data["state_root"] == "/var/lib/dutkit-os-setup"
    assert data["unit_sha256"] == hashlib.sha256(unit_bytes).hexdigest()
    assert isinstance(data["plan_digest"], str) and re.fullmatch("[0-9a-f]{64}", data["plan_digest"]) is not None
    assert isinstance(data["actions"], list) and len(data["actions"]) <= 3
    assert len(set(data["actions"])) == len(data["actions"])
    assert all(action in {"install_unit", "daemon_reload", "start"} for action in data["actions"])
    assert start or "start" not in data["actions"]
    assert type(data["noop"]) is bool and data["noop"] == (not data["actions"])
    return data


def os_setup_files_state(unit_path, ownership_root):
    import stat
    records = []
    total = 0
    paths = [unit_path] if unit_path.exists() or unit_path.is_symlink() else []
    if ownership_root.exists() or ownership_root.is_symlink():
        root_meta = ownership_root.lstat()
        assert stat.S_ISDIR(root_meta.st_mode) and root_meta.st_uid == 0 and root_meta.st_mode & 0o777 == 0o700
        paths.append(ownership_root)
        for root, dirs, files in os.walk(ownership_root, followlinks=False):
            assert len(Path(root).relative_to(ownership_root).parts) <= 4
            paths.extend(Path(root) / name for name in sorted(dirs + files))
            assert len(paths) <= 64
    for path in paths:
        metadata = path.lstat()
        assert metadata.st_uid == 0 and not metadata.st_mode & 0o022
        if stat.S_ISDIR(metadata.st_mode):
            records.append((str(path), metadata.st_ino, metadata.st_uid, metadata.st_mode))
        else:
            assert stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1 and metadata.st_size <= 262144
            total += metadata.st_size
            assert total <= 1048576
            records.append((str(path), metadata.st_ino, metadata.st_uid, metadata.st_mode,
                            metadata.st_mtime_ns, hashlib.sha256(path.read_bytes()).digest()))
    return tuple(records)


def product_os_setup(report, topology, unit_bytes, unit_path):
    require_guest(sys.argv[1] if len(sys.argv) == 2 else "")
    report["phase"] = "product-os-setup-local-preview"
    private = Path("/root/dutkit-vm-os-setup")
    private.mkdir(mode=0o700)
    root_topology = private / "transport.toml"
    root_topology.write_bytes(topology.read_bytes())
    root_topology.chmod(0o600)
    ownership = Path("/var/lib/dutkit-os-setup")
    assert not unit_path.exists() and not ownership.exists()
    protected_sources = (root_topology, topology, Path("/etc/passwd"), Path("/etc/group"),
                         Path("/etc/ssh/sshd_config"), Path("/etc/ssh/sshd_config.d/00-fixture.conf"),
                         Path("/etc/ssh/sshd_config.d/50-dutkit-vmlan.conf"))
    key_paths = (Path("/home/dutkit"), Path("/home/dutkit/.ssh"),
                 Path("/home/dutkit/.ssh/vm_transport"), Path("/home/dutkit/.ssh/known_hosts"))

    def outside_target():
        runtime = sorted((FIXTURE / "runtime").iterdir())
        assert len(runtime) <= 16
        # Inspect only file metadata, never open SQLite or copy private keys.
        metadata = tuple((str(path), info.st_ino, info.st_uid, info.st_gid, info.st_mode, info.st_size,
                          info.st_mtime_ns, info.st_ctime_ns)
                         for path in (*key_paths, *runtime) for info in (path.lstat(),))
        packages = call(["dpkg-query", "-W", "-f=${binary:Package}=${Version}=${db:Status-Status}\\n"]).stdout
        assert len(packages) <= 65536
        return component_logs_fingerprints(protected_sources), metadata, hashlib.sha256(packages).digest()

    non_target = outside_target()
    gateway_pid = call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout
    assert gateway_pid.strip().isdigit() and gateway_pid.strip() != b"0"
    preview = json.loads(call(local_setup_arguments(root_topology, "plan")).stdout)
    assert preview["ok"] is True
    validate_os_setup_review(preview["data"]["os_setup"], unit_bytes)
    assert not unit_path.exists() and not ownership.exists()
    report["phase"] = "product-os-setup-no-tty-and-declined"
    call(local_setup_arguments(root_topology, "apply"), expected=2)
    declined = setup_pty(local_setup_arguments(root_topology, "apply"), approve=False)
    assert declined.returncode == 7 and not declined.approval_sent
    assert not unit_path.exists() and not ownership.exists()
    report["phase"] = "product-os-setup-foreign-identical-rejection"
    unit_path.write_bytes(unit_bytes)
    unit_path.chmod(0o644)
    foreign = component_logs_fingerprints((unit_path,))
    call(local_setup_arguments(root_topology, "plan"), expected=4)
    refused = setup_pty(local_setup_arguments(root_topology, "apply"), approve=True)
    assert refused.returncode == 4 and not refused.approval_sent
    uninstall_help = call(["/fixture/dutkit", "uninstall", "--help"], expected=None)
    review_supported = uninstall_help.returncode == 0
    removal_supported = review_supported and b"--recover" in uninstall_help.stdout
    uninstall = ["/fixture/dutkit", "--output", "json", "uninstall", "--plan",
                 "--topology", str(root_topology), "--host", "compute"]
    if review_supported:
        foreign_review = json.loads(call(uninstall, expected=4).stdout)
        assert foreign_review["ok"] is False and foreign_review["error"]["code"] == "CONFLICT"
    removal = [arg if arg != "--plan" else "--apply" for arg in uninstall]
    if removal_supported:
        foreign_apply = setup_pty(removal, approve=True)
        assert foreign_apply.returncode == 4 and not foreign_apply.approval_sent
    assert component_logs_fingerprints((unit_path,)) == foreign and not ownership.exists()
    # This file was created by this test solely as the foreign-identical case.
    # Never ask product setup to adopt or delete it.
    assert unit_path.read_bytes() == unit_bytes
    unit_path.unlink()
    call(["systemctl", "daemon-reload"])

    def apply(start=False, noop=False):
        result = setup_pty(local_setup_arguments(root_topology, "apply", start=start), approve=True)
        assert result.returncode == 0 and result.approval_sent
        envelope = json.loads(result.stdout)
        assert envelope["ok"] is True
        review = validate_os_setup_review(envelope["data"]["os_setup"], unit_bytes, applied=True, start=start)
        assert review["noop"] is noop
        assert unit_path.read_bytes() == unit_bytes
        assert call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout == gateway_pid
        assert call(["systemctl", "is-enabled", TRANSPORT_UNIT], expected=None).stdout == b"disabled\n"

    def inactive():
        assert call(["systemctl", "is-active", TRANSPORT_UNIT], expected=None).stdout == b"inactive\n"
        assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == b""

    def review_uninstall(active):
        state = os_setup_files_state(unit_path, ownership)
        properties = ["systemctl", "show", "-p", "MainPID", "-p", "ActiveState",
                      "-p", "UnitFileState", TRANSPORT_UNIT]
        before = call(properties).stdout
        listeners = call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout
        envelope = json.loads(call(uninstall).stdout)
        assert envelope["ok"] is True
        plan = envelope["data"]
        assert plan["scope"] == "local_compute_lan_os_uninstall"
        assert plan["owned"] is True and plan["application_available"] is removal_supported
        assert plan["unit"] == str(unit_path) and plan["manifest"] == str(ownership / "manifest.json")
        assert plan["service"]["active"] == ("active" if active else "inactive")
        actions = ["remove_unit", "daemon_reload", "remove_manifest"]
        assert plan["actions"] == (["stop_unit"] + actions if active else actions)
        assert os_setup_files_state(unit_path, ownership) == state
        assert call(properties).stdout == before
        assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == listeners
        assert call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout == gateway_pid

    report["phase"] = "product-os-setup-install-without-start"
    apply()
    inactive()
    report["phase"] = "product-os-uninstall-review-inactive"
    if review_supported:
        review_uninstall(active=False)
    before = os_setup_files_state(unit_path, ownership)
    assert ownership.is_dir()
    report["phase"] = "product-os-setup-repeat-inactive-noop"
    apply(noop=True)
    inactive()
    assert os_setup_files_state(unit_path, ownership) == before
    report["phase"] = "product-os-setup-explicit-start"
    apply(start=True)
    wait_forwarded(report)
    assert forwarded_cli("connect")["mcp_compatible"] is True
    report["phase"] = "product-os-uninstall-review-active"
    if review_supported:
        review_uninstall(active=True)
    assert forwarded_cli("connect")["mcp_compatible"] is True
    before = os_setup_files_state(unit_path, ownership)
    active_pid = call(["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]).stdout
    report["phase"] = "product-os-setup-repeat-active-noop"
    apply(noop=True)
    assert call(["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]).stdout == active_pid
    assert os_setup_files_state(unit_path, ownership) == before
    report["phase"] = "product-os-setup-manual-stop-preserved"
    stop_generated_transport()
    before = os_setup_files_state(unit_path, ownership)
    apply(noop=True)
    inactive()
    assert os_setup_files_state(unit_path, ownership) == before
    forwarded_cli("connect", expected=5)
    report["phase"] = "product-os-setup-explicit-restart"
    apply(start=True)
    wait_forwarded(report)
    assert forwarded_cli("connect")["mcp_compatible"] is True
    assert outside_target() == non_target
    report["os_setup"] = {"verified": True, "scope": "product-compute-only-LAN-one-unit",
                          "preview_local_read_only": True, "no_tty_rejected": True, "declined_unchanged": True,
                          "foreign_identical_rejected": True, "install_without_start": True,
                          "explicit_start_forwarded_MCP": True, "repeated_apply_noop": True,
                          "manual_stop_preserved": True, "gateway_pid_unchanged": True,
                          "enabled_on_boot": False, "fixture_installed_packages_not_product": True,
                          "non_target_sources_packages_keys_runtime_metadata_unchanged": True,
                          "approval_from_displayed_tty_digest_only": True, "mutation_replayed": False}
    report["checks"].append("actual-product-compute-os-setup-exact-TTY-digest-noop-stop-preservation")
    if not review_supported:
        return
    report["uninstall_plan"] = {
        "verified": True, "owned_active": True, "owned_inactive": True,
        "foreign_identical_rejected": True, "unit_manifest_unchanged": True,
        "service_and_listeners_unchanged": True, "application_available": removal_supported,
    }
    report["checks"].append("actual-product-compute-uninstall-plan-read-only")
    if not removal_supported:
        return

    def remove(active):
        before = os_setup_files_state(unit_path, ownership)
        assert json.loads(call(removal, expected=2, user=True).stdout)["error"]["code"] == "LOCAL_ROOT_REQUIRED"
        assert json.loads(call(removal, expected=2).stdout)["error"]["code"] == "INTERACTIVE_REQUIRED"
        declined = setup_pty(removal, approve=False)
        assert declined.returncode == 7
        assert os_setup_files_state(unit_path, ownership) == before
        if active:
            assert forwarded_cli("connect")["mcp_compatible"] is True
        result = setup_pty(removal, approve=True)
        if result.returncode != 0:
            raise RuntimeError(f"uninstall failed: {result.returncode} {result.stdout[:512]!r}")
        applied = json.loads(result.stdout)["data"]
        assert applied["applied"] is True
        assert ("stop_unit" in applied["actions"]) == active
        assert not unit_path.exists()
        assert {entry.name for entry in ownership.iterdir()} == {"retired.json"}
        assert call(["systemctl", "show", "-p", "LoadState", "--value",
                     TRANSPORT_UNIT], expected=None).stdout == b"not-found\n"
        assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == b""
        assert call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout == gateway_pid
        retired = component_logs_fingerprints((ownership / "retired.json",))
        repeat = setup_pty(removal, approve=True)
        assert repeat.returncode == 0 and json.loads(repeat.stdout)["data"]["actions"] == []
        assert component_logs_fingerprints((ownership / "retired.json",)) == retired
        assert outside_target() == non_target

    report["phase"] = "product-os-uninstall-active"
    dropin = unit_path.with_name(unit_path.name + ".d")
    stale = setup_pty(removal, approve=True, before_answer=dropin.mkdir)
    assert stale.returncode == 4 and json.loads(stale.stdout)["error"]["code"] == "STALE_PLAN"
    assert dropin.is_dir()
    dropin.rmdir()
    sentinel = unit_path.with_name("dutkit-uninstall-fixture-sentinel.service")
    sentinel.write_text(f"[Unit]\nPartOf={TRANSPORT_UNIT}\n[Service]\nExecStart=/usr/bin/sleep infinity\n")
    sentinel.chmod(0o644)
    call(["systemctl", "daemon-reload"])
    call(["systemctl", "start", sentinel.name])
    sentinel_status = ["systemctl", "show", "-p", "MainPID", "--value", sentinel.name]
    sentinel_pid = call(sentinel_status).stdout
    files = component_logs_fingerprints((sentinel, unit_path, ownership / "manifest.json"))
    conflict = setup_pty(removal, approve=True)
    assert conflict.returncode == 4 and not conflict.approval_sent
    assert json.loads(conflict.stdout)["error"]["code"] == "CONFLICT"
    assert component_logs_fingerprints((sentinel, unit_path, ownership / "manifest.json")) == files
    assert call(sentinel_status).stdout == sentinel_pid
    sentinel.write_text("[Service]\nExecStart=/usr/bin/sleep infinity\n")
    call(["systemctl", "daemon-reload"])
    files = component_logs_fingerprints((sentinel,))
    remove(active=True)
    assert component_logs_fingerprints((sentinel,)) == files
    assert call(sentinel_status).stdout == sentinel_pid
    forwarded_cli("connect", expected=5)
    apply()
    report["phase"] = "product-os-uninstall-inactive"
    remove(active=False)
    report["checks"].append("actual-product-compute-uninstall-active-inactive-and-noop")

    pending = ownership / "pending.json"
    checkpoints = []
    for checkpoint, syscall, active, expected_actions in [
        ("stop_sent", 74, True, ["remove_unit", "daemon_reload", "remove_manifest"]),
        ("unlink_intent", 263, False, ["daemon_reload", "remove_manifest"]),
        ("reloaded", 74, False, ["remove_manifest"]),
        ("retired", 74, False, []),
        ("reload_sent", 74, False, None),
    ]:
        report["phase"] = f"product-os-uninstall-interruption-{checkpoint}"
        apply(start=active)
        if active:
            wait_forwarded(report)
        interrupted = setup_pty(removal, approve=True, interruption=(pending, checkpoint, syscall))
        assert interrupted.returncode == -9 and interrupted.approval_sent
        assert pending.read_bytes().splitlines()[-1] == json.dumps(checkpoint).encode()
        report["uninstall_last_interrupted_checkpoint"] = checkpoint
        unchanged = os_setup_files_state(unit_path, ownership)
        assert json.loads(call(uninstall, expected=4).stdout)["error"]["code"] == "NEEDS_RECOVERY"
        assert json.loads(call(local_setup_arguments(root_topology, "plan"),
                               expected=4).stdout)["error"]["code"] == "NEEDS_RECOVERY"
        blocked = setup_pty(removal, approve=True)
        assert blocked.returncode == 4 and not blocked.approval_sent
        blocked = setup_pty(local_setup_arguments(root_topology, "apply"), approve=True)
        assert blocked.returncode == 4 and not blocked.approval_sent
        assert os_setup_files_state(unit_path, ownership) == unchanged
        if checkpoint == "stop_sent":
            assert forwarded_cli("connect")["mcp_compatible"] is True
            blocked = json.loads(call(uninstall + ["--recover"]).stdout)["data"]
            assert blocked["recovery_blocked"] is True
            # Fixture supplies a known stopped state; product must never replay stop.
            stop_generated_transport()
        planned = json.loads(call(uninstall + ["--recover"]).stdout)["data"]
        assert planned["journal_checkpoint"] == checkpoint
        result = setup_pty(removal + ["--recover"], approve=True)
        if expected_actions is None:
            assert planned["recovery_blocked"] is True
            assert result.returncode == 4 and not result.approval_sent
            assert json.loads(result.stdout)["error"]["code"] == "NEEDS_RECOVERY"
            assert os_setup_files_state(unit_path, ownership) == unchanged
            # Preserve the ambiguous journal in the disposable fixture, then
            # reset this fixture for the transport scenarios that follow.
            ownership.rename(private / "blocked-reload-evidence")
            call(["systemctl", "daemon-reload"])
        else:
            assert planned["recovery_blocked"] is False and planned["actions"] == expected_actions
            assert result.returncode == 0 and result.approval_sent
            assert json.loads(result.stdout)["data"]["actions"] == expected_actions
            assert not pending.exists() and not unit_path.exists()
            assert {entry.name for entry in ownership.iterdir()} == {"retired.json"}
        assert call(sentinel_status).stdout == sentinel_pid
        assert outside_target() == non_target
        checkpoints.append(checkpoint)
    report["phase"] = "product-os-uninstall-inode-replacement"
    apply()
    original = private / "original-managed-unit"
    replacement = private / "identical-foreign-replacement"
    replacement.write_bytes(unit_bytes)
    replacement.chmod(0o644)
    replacement_inode = replacement.stat().st_ino

    def replace_owned_inode():
        unit_path.rename(original)
        replacement.rename(unit_path)

    stale = setup_pty(removal, approve=True, before_answer=replace_owned_inode)
    assert stale.returncode == 4 and json.loads(stale.stdout)["error"]["code"] == "STALE_PLAN"
    assert original.read_bytes() == unit_bytes and unit_path.read_bytes() == unit_bytes
    assert unit_path.stat().st_ino == replacement_inode != original.stat().st_ino
    assert not pending.exists() and (ownership / "manifest.json").is_file()
    assert json.loads(call(uninstall, expected=4).stdout)["error"]["code"] == "CONFLICT"
    assert call(sentinel_status).stdout == sentinel_pid
    assert outside_target() == non_target
    # Both files and the stale manifest belong to this isolated fixture.
    unit_path.rename(replacement)
    ownership.rename(private / "inode-conflict-evidence")
    call(["systemctl", "daemon-reload"])
    report["product_os_uninstall"] = {
        "verified": True, "active_and_inactive": True, "foreign_and_stale_rejected": True,
        "repeat_noop": True, "foreign_service_pid_unchanged": True, "interrupted": checkpoints,
        "uncertain_reload_blocked": True, "automatic_replay": False, "replacement_inode_preserved": True,
    }
    report["checks"].append("actual-uninstall-process-exit-recovery-and-no-uncertain-replay")
    call(["systemctl", "stop", sentinel.name])
    sentinel.unlink()
    call(["systemctl", "daemon-reload"])
    apply(start=True)
    wait_forwarded(report)


def product_release_switch(report):
    import shutil
    import signal
    import tomllib

    require_guest(sys.argv[1] if len(sys.argv) == 2 else "")
    uid = 10001
    inputs = FIXTURE / "release-inputs"
    installation = FIXTURE / "release-under-test"
    slots = installation / "slots"
    runtime = installation / "runtime"
    archives = FIXTURE / "release-test-evidence"
    for path in (inputs, inputs / "baseline", inputs / "candidate", installation, slots, runtime, archives):
        path.mkdir(mode=0o700, exist_ok=path.is_relative_to(inputs))
        path.chmod(0o700)
        os.chown(path, uid, uid)

    def write(path, data):
        path.write_bytes(data)
        path.chmod(0o600)
        os.chown(path, uid, uid)

    def put(path, data):
        write(path, json.dumps(data).encode())

    def sha(path):
        return hashlib.sha256(path.read_bytes()).hexdigest()

    pin = inputs / "trust.toml"
    base = sha(inputs / "baseline/manifest.toml")
    candidate = sha(inputs / "candidate/manifest.toml")
    public = tomllib.loads(pin.read_text())["public_key_ed25519"]
    key_sha = hashlib.sha256(bytes.fromhex(public)).hexdigest()
    shutil.copytree(inputs / "baseline", slots / base)
    call(["chown", "-R", f"{uid}:{uid}", str(slots / base)])
    pointer = installation / "active.json"
    pending = installation / "switch.pending"
    receipt = FIXTURE / "upgrade-backup.json"
    write(installation / "maintenance.lock", b"")
    put(pointer, {"schema": 1, "generation": 0, "active": base, "previous": None})
    policy_path = installation / "compatibility.json"
    policy = {"schema": 1, "key_sha256": key_sha, "baseline": base, "candidate": candidate}
    put(policy_path, policy)
    write(installation / "lab.toml", (FIXTURE / "lab.toml").read_bytes().replace(b"18765", b"19765"))
    write(installation / "credentials.json", (FIXTURE / "credentials.json").read_bytes())
    write(installation / "fixtures.json", (FIXTURE / "fixtures.json").read_bytes())
    original_config = component_logs_fingerprints(
        (installation / "lab.toml", installation / "credentials.json", installation / "fixtures.json"))
    instance = [str(FIXTURE / "dutkit"), "--output", "json", "upgrade", "--installation-dir",
                str(installation), "--trusted-key-file", str(pin)]
    upgrade = instance + ["--bundle-dir", str(inputs / "candidate"), "--backup-receipt", str(receipt)]
    rollback = instance + ["--rollback", "--backup-receipt", str(receipt)]
    recover = instance + ["--recover"]
    daemon = None

    def state():
        return json.loads(pointer.read_bytes())

    def job_cli(*args, expected=0):
        pair_cli = str(slots / state()["active"] / "dutkit")
        result = call([pair_cli, "--endpoint", "http://127.0.0.1:19765",
                       "--token-file", str(FIXTURE / "alice.token"), "--timeout", "2",
                       "--output", "json", *args], expected=expected, user=True)
        return json.loads(result.stdout)["data"]

    def assert_pair(digest, source):
        assert state()["active"] == digest
        location = slots / digest
        asserted = tomllib.loads((inputs / source / "manifest.toml").read_text())
        assert sha(location / "manifest.toml") == digest
        for artifact in asserted["artifacts"]:
            assert sha(location / artifact["name"]) == artifact["sha256"]

    def start():
        nonlocal daemon
        daemon = subprocess.Popen(instance + ["--serve"], env=ENV, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL, user=uid, group=uid, extra_groups=[])
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and daemon.poll() is None:
            try:
                assert job_cli("health")["backend"] == "mock"
                assert job_cli("connect")["mcp_compatible"] is True
                return
            except CommandFailure:
                time.sleep(0.1)
        raise RuntimeError("guarded mock gateway not ready")

    def stop():
        nonlocal daemon
        daemon.send_signal(signal.SIGTERM)
        assert daemon.wait(timeout=10) == 0
        daemon = None
        run = json.loads((installation / "gateway.run").read_bytes())
        assert run["clean"] is True
        # Offline fixture backup; no product CLI reads or restores these files.
        for source in (runtime / "runtime.sqlite", installation / "lab.toml"):
            shutil.copyfile(source, archives / f"backup-{run['serial']}-{source.name}")
        put(receipt, {"schema": 1, "generation": state()["generation"],
                      "run_serial": run["serial"], "offline_backup_confirmed": True})

    def unchanged_runtime():
        return component_logs_fingerprints((runtime / "runtime.sqlite",))

    def perform(args, expected=0, approve=True, **kwargs):
        result = setup_pty(args + ["--apply"], approve=approve, uid=uid, **kwargs)
        assert result.returncode == expected
        return result

    def error(args, code, rc=4):
        result = call(args, expected=rc, user=True)
        assert json.loads(result.stdout or result.stderr)["error"]["code"] == code

    def exchange(key):
        lease = job_cli("lease", "acquire", "bench-uart-01")["lease_id"]
        args = ["uart", "test-exchange", "bench-uart-01", "--lease-id", lease,
                "--profile", "mock-loopback-v1", "--idempotency-key", key]
        job = job_cli(*args)["job_id"]
        deadline = time.monotonic() + 8
        while job_cli("jobs", "status", job)["state"] != "succeeded":
            assert time.monotonic() < deadline
            time.sleep(0.06)
        job_cli("lease", "release", lease)
        return args, job

    try:
        report["phase"] = "release-switch-baseline-and-maintenance"
        assert_pair(base, "baseline")
        start()
        error(upgrade + ["--plan"], "BUSY")
        before_job = exchange("before-release-switch")
        stop()
        frozen_db = unchanged_runtime()
        assert (installation / "gateway.run").is_file()
        error(upgrade + ["--apply"], "INTERACTIVE_REQUIRED", rc=2)
        assert perform(upgrade, expected=7, approve=False).approval_sent is False
        assert state()["generation"] == 0 and not pending.exists()
        raced = perform(upgrade, expected=4, before_answer=start)
        assert json.loads(raced.stdout)["error"]["code"] == "BUSY"
        assert state()["generation"] == 0 and not pending.exists()
        stop()
        frozen_db = unchanged_runtime()
        foreign = slots / candidate
        foreign.mkdir(mode=0o700)
        os.chown(foreign, uid, uid)
        write(foreign / "foreign", b"fixture marker")
        error(upgrade + ["--plan"], "CONFLICT")
        assert (foreign / "foreign").read_bytes() == b"fixture marker"
        foreign.rename(archives / "foreign-slot")
        put(policy_path, {**policy, "candidate": "0" * 64})
        error(upgrade + ["--plan"], "CONFLICT")
        put(policy_path, policy)
        signature = inputs / "candidate/manifest.ed25519"
        original_signature = signature.read_bytes()
        write(signature, bytes([original_signature[0] ^ 1]) + original_signature[1:])
        error(upgrade + ["--plan"], "INVALID_ARGUMENT", rc=2)
        write(signature, original_signature)
        original_pin = pin.read_bytes()
        write(pin, original_pin.replace(public.encode(), b"01" * 32))
        error(upgrade + ["--plan"], "INVALID_ARGUMENT", rc=2)
        write(pin, original_pin)
        candidate_daemon = inputs / "candidate/dutkitd"
        original_daemon = candidate_daemon.read_bytes()
        write(candidate_daemon, bytes([original_daemon[0] ^ 1]) + original_daemon[1:])
        error(upgrade + ["--plan"], "INVALID_ARGUMENT", rc=2)
        write(candidate_daemon, original_daemon)
        candidate_manifest = inputs / "candidate/manifest.toml"
        original_manifest = candidate_manifest.read_bytes()
        for field in ("arch", "schema"):
            write(candidate_manifest, (inputs / f"negative/{field}.toml").read_bytes())
            write(signature, (inputs / f"negative/{field}.ed25519").read_bytes())
            error(upgrade + ["--plan"], "INVALID_ARGUMENT", rc=2)
        write(candidate_manifest, original_manifest)
        write(signature, original_signature)
        checkpoints = []

        def interrupted(name, ready, active, discard):
            report["phase"] = "release-switch-interruption-" + name
            perform(upgrade, expected=-9, interruption=(pending, ready, 74))
            assert pending.is_file() and state()["active"] == active
            error(upgrade + ["--plan"], "NEEDS_RECOVERY")
            error(instance + ["--serve"], "NEEDS_RECOVERY")
            assert unchanged_runtime() == frozen_db
            recorded = pending.read_bytes()
            journal = json.loads(recorded)
            journal["before"]["generation"] += 50
            put(pending, journal)
            refused = pending.read_bytes()
            error(recover + ["--plan"], "NEEDS_RECOVERY")
            error(instance + ["--serve"], "NEEDS_RECOVERY")
            assert pending.read_bytes() == refused
            write(pending, recorded)
            observed = json.loads(call(recover + ["--plan"], user=True).stdout)["data"]
            assert observed["active"] == active and observed["switch_required"] is False
            perform(recover)
            assert not pending.exists() and unchanged_runtime() == frozen_db
            assert_pair(active, "baseline" if active == base else "candidate")
            for path in discard:
                path.rename(archives / (name + "-" + path.name))
            checkpoints.append(name)

        interrupted("partial-pair", lambda: (foreign / "dutkit").is_file()
                    and not (foreign / "dutkitd").exists(), base, [foreign])
        next_pointer = installation / "next-1"
        interrupted("before-pointer", next_pointer.is_file, base, [foreign, next_pointer])
        report["phase"] = "release-switch-apply"
        applied = json.loads(perform(upgrade).stdout)
        assert applied["applied"] and applied["data"]["activation_verified"] is False
        assert unchanged_runtime() == frozen_db
        assert_pair(candidate, "candidate")
        start()
        assert job_cli("jobs", "status", before_job[1])["state"] == "succeeded"
        after_job = exchange("after-release-switch")
        stop()
        frozen_db = unchanged_runtime()
        report["phase"] = "release-switch-rollback"
        perform(rollback)
        assert_pair(base, "baseline")
        assert unchanged_runtime() == frozen_db
        start()
        for args, job in (before_job, after_job):
            assert job_cli("jobs", "status", job)["state"] == "succeeded"
            assert job_cli(*args)["job_id"] == job
        stop()
        frozen_db = unchanged_runtime()
        foreign.rename(archives / "previously-rolled-back-candidate")
        interrupted("after-pointer", lambda: state()["active"] == candidate, candidate, [])
        start()
        children = {int(pid) for task in Path(f"/proc/{daemon.pid}/task").iterdir()
                    for pid in (task / "children").read_text().split()}
        assert len(children) == 1
        child = children.pop()
        assert Path(f"/proc/{child}/exe").resolve() == slots / candidate / "dutkitd"
        daemon.kill()
        assert daemon.wait(timeout=10) == -9
        daemon = None
        try:
            error(rollback + ["--plan"], "BUSY")
        finally:
            os.kill(child, signal.SIGKILL)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            refused = call(rollback + ["--plan"], expected=4, user=True)
            if json.loads(refused.stdout)["error"]["code"] == "NEEDS_RECOVERY":
                break
            time.sleep(0.04)
        else:
            raise RuntimeError("unclean launcher stop did not fail closed")
        assert component_logs_fingerprints(
            (installation / "lab.toml", installation / "credentials.json", installation / "fixtures.json")) == original_config
        report["release_switch"] = {
            "verified": True, "pair_hashes_verified": True, "active_gateway_holds_lock": True,
            "runtime_unchanged_during_switches": True, "health_and_mcp_after_explicit_start": True,
            "jobs_and_idempotency_survive_rollback": True, "process_exits": checkpoints,
            "concurrent_launch_and_unclean_stop_blocked": True,
            "wrong_signer_signature_artifact_arch_schema_rejected": True,
            "ambiguous_journal_preserved": True, "daemon_retains_lock_after_launcher_exit": True,
        }
    finally:
        if daemon is not None and daemon.poll() is None:
            daemon.terminate()
            daemon.wait(timeout=10)


def prepare_gateway_files():
    call(["groupadd", "--gid", "10001", "dutkit"])
    call(["useradd", "--uid", "10001", "--gid", "10001", "--no-create-home",
          "--shell", "/usr/sbin/nologin", "dutkit"])
    call(["chown", "-R", "10001:10001", "/fixture"])
    FIXTURE.chmod(0o700)
    for binary in ("dutkit", "dutkitd"):
        (FIXTURE / binary).chmod(0o700)
    provision_mock_gateway()


def coloc02_plan():
    topology = FIXTURE / "topology.toml"
    topology.write_text('''schema_version = 1
ssh_access = []
[[hosts]]
id = "local"
roles = ["workstation", "compute", "gateway"]
ssh_address = "127.0.0.1"
ssh_port = 22
user = "dutkit"
uid = 10001
[[routes]]
id = "coloc02"
mode = "lan"
gateway = "local"
compute = "local"
workstation = "local"
mcp_port = 18765
agent_port = 28765
''')
    call(["chown", "10001:10001", str(topology)])
    reviewed = cli("setup", "--plan", "--topology", str(topology), "--host", "local")["data"]
    assert set(reviewed["roles"]) == {"workstation", "compute", "gateway"}
    assert not reviewed["files"] and not reviewed["restrictions"]
    runtime, endpoint = reviewed["steps"]
    assert runtime["kind"] == "gateway_runtime" and runtime["bind"] == "127.0.0.1"
    assert endpoint["kind"] == "agent_endpoint" and endpoint["bind"] == "127.0.0.1" and endpoint["port"] == 18765
    return {"roles": reviewed["roles"], "steps": [runtime["kind"], endpoint["kind"]],
            "generated_file_count": 0, "endpoint": "127.0.0.1:18765"}


def mcp_auth_status(port):
    statuses = {}
    request = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26", "capabilities": {},
        "clientInfo": {"name": "dutkit-coloc-fixture", "version": "1"}}}
    for label, auth in (("missing_token", {}), ("invalid_token", {"Authorization": "Bearer " + "0" * 64})):
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        try:
            connection.request("POST", "/mcp", json.dumps(request), {
                "Content-Type": "application/json", "Accept": "application/json, text/event-stream", **auth})
            response = connection.getresponse()
            assert response.status == 401 and response.getheader("Mcp-Session-Id") is None
            statuses[label] = response.status
        finally:
            connection.close()
    return statuses


@contextmanager
def forwarded_mcp_session(token, *, close=True):
    session = None
    version = "2025-03-26"
    request_id = 0

    def request(method=None, params=None, *, status=200):
        nonlocal session, request_id
        headers = {"Accept": "application/json, text/event-stream", "Authorization": f"Bearer {token}"}
        if session is not None:
            headers.update({"Mcp-Session-Id": session, "MCP-Protocol-Version": version})
        body = None
        if method is not None:
            payload = {"jsonrpc": "2.0", "method": method}
            if params is not None:
                payload["params"] = params
            if status == 200:
                request_id += 1
                payload["id"] = request_id
            body = json.dumps(payload)
            headers["Content-Type"] = "application/json"
        connection = http.client.HTTPConnection("127.0.0.1", 28765, timeout=5)
        try:
            connection.request("POST" if method else "DELETE", "/mcp", body, headers)
            response = connection.getresponse()
            assert response.status == status
            session = response.getheader("Mcp-Session-Id") or session
            raw = response.read(65537)
        finally:
            connection.close()
        assert len(raw) <= 65536
        if status != 200:
            assert not raw
            return None
        if not raw.lstrip().startswith(b"{"):
            raw, = [line[5:].strip() for line in raw.splitlines() if line.startswith(b"data:") and line[5:].strip()]
        reply = json.loads(raw)
        assert reply["jsonrpc"] == "2.0" and reply["id"] == request_id
        return reply["result"]

    try:
        initialized = request("initialize", {"protocolVersion": version, "capabilities": {},
                                            "clientInfo": {"name": "dutkit-vm-mcp-probe", "version": "1"}})
        assert session and initialized["serverInfo"]["name"] == "dutkitd"
        version = initialized["protocolVersion"]
        request("notifications/initialized", status=202)
        yield session, request
    finally:
        if close and session is not None:
            request(status=202)


def forwarded_mcp_tool(request, tool, arguments, error=None):
    result = request("tools/call", {"name": tool, "arguments": arguments})
    envelope = result["structuredContent"]
    assert result.get("isError", False) is (error is not None)
    assert envelope["ok"] is (error is None)
    if error is not None:
        assert envelope["error"]["code"] == error
        return envelope["error"]["code"]
    return envelope["data"]


def tunnel_auth():
    listener, = call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout.splitlines()
    assert listener.split()[3] == b"127.0.0.1:28765"
    token = (FIXTURE / "alice.token").read_text().strip()
    invalid = "0" * 64
    assert token and token != invalid
    api = {}
    for label, credential, expected in (("missing_token", None, 401), ("invalid_token", invalid, 401),
                                        ("valid_token", token, 200)):
        headers = {"Authorization": f"Bearer {credential}"} if credential is not None else {}
        connection = http.client.HTTPConnection("127.0.0.1", 28765, timeout=5)
        try:
            connection.request("GET", "/api/v1/health", headers=headers)
            response = connection.getresponse()
            body = response.read(65537)
            assert response.status == expected and len(body) <= 65536
            api[label] = response.status
        finally:
            connection.close()
        envelope = json.loads(body)
        if expected == 401:
            assert envelope["ok"] is False and envelope["error"]["code"] == "UNAUTHORIZED"
        else:
            assert envelope["ok"] is True and envelope["data"]["backend"] == "mock"
    mcp = mcp_auth_status(28765)
    with forwarded_mcp_session(token) as (_, request):
        assert forwarded_mcp_tool(request, "lab_health", {})["backend"] == "mock"
    return {"verified": True, "api_health_status": api, "mcp_initialize_status": {**mcp, "valid_token": 200},
            "unauthenticated_mcp_session_created": False, "authenticated_mcp_health": "mock"}


def issue_second_tester():
    call(["/fixture/dutkitd", "credentials", "issue", "--store", "/fixture/credentials.json",
          "--credential-id", "bob-key", "--principal", "bob", "--role", "tester",
          "--token-file", "/fixture/bob.token"], user=True)
    return {"second_tester_issued": True}


def mcp_lease_ttl():
    alice = (FIXTURE / "alice.token").read_text().strip()
    bob = (FIXTURE / "bob.token").read_text().strip()
    assert alice and bob and alice != bob
    device = "bench-uart-01"
    ttl = 15
    with forwarded_mcp_session(alice) as (first_id, first), forwarded_mcp_session(bob) as (second_id, second):
        assert first_id != second_id
        first_lease = forwarded_mcp_tool(first, "lab_acquire", {"device_id": device, "ttl_seconds": ttl})
        assert device in first_lease["members"] and 0 < first_lease["expires_in_ms"] <= ttl * 1000
        started = time.monotonic()
        busy = forwarded_mcp_tool(second, "lab_acquire", {"device_id": device}, error="BUSY")
        time.sleep(max(0, ttl + 0.05 - (time.monotonic() - started)))
        expired = forwarded_mcp_tool(first, "lab_renew", {"lease_id": first_lease["lease_id"], "ttl_seconds": ttl},
                                     error="LEASE_EXPIRED")
        successor = forwarded_mcp_tool(second, "lab_acquire", {"device_id": device})
        assert successor["lease_id"] != first_lease["lease_id"] and successor["group_id"] == first_lease["group_id"]
        assert successor["members"] == first_lease["members"] and successor["expires_in_ms"] > 0
        forwarded_mcp_tool(second, "lab_release", {"lease_id": successor["lease_id"]})
    return {"verified": True, "transport": "mcp-tools-call", "independent_sessions": True, "ttl_seconds": ttl,
            "second_acquire_before_expiry": busy, "first_renew_after_expiry": expired,
            "successor_is_new_same_group": True, "successor_released": True}


def coloc02_leases():
    device = "bench-uart-01"
    bob, observer = "/fixture/bob.token", "/fixture/observer.token"
    for principal, role, token_file in (("bob", "tester", bob), ("observer", "observer", observer)):
        call(["/fixture/dutkitd", "credentials", "issue", "--store", "/fixture/credentials.json",
              "--credential-id", f"{principal}-key", "--principal", principal, "--role", role,
              "--token-file", token_file], user=True)
    results = {}
    assert len(cli("devices", "list", token_file=observer)["data"]) == 1
    results["observer_acquire"] = cli("lease", "acquire", device, expected=3, token_file=observer)["error"]["code"]
    assert results["observer_acquire"] == "FORBIDDEN"
    lease = cli("lease", "acquire", device)["data"]["lease_id"]
    results["concurrent_acquire"] = cli("lease", "acquire", device, expected=4, token_file=bob)["error"]["code"]
    results["foreign_release"] = cli("lease", "release", lease, expected=3, token_file=bob)["error"]["code"]
    assert results["concurrent_acquire"] == "BUSY" and results["foreign_release"] == "FORBIDDEN"
    assert cli("lease", "renew", lease)["data"]["lease_id"] == lease
    cli("lease", "release", lease)
    short_lease = cli("lease", "acquire", device, "--ttl", "15", token_file=bob)["data"]["lease_id"]
    assert short_lease != lease
    time.sleep(15.05)
    results["renew_expired"] = cli("lease", "renew", short_lease, expected=4, token_file=bob)["error"]["code"]
    assert results["renew_expired"] == "LEASE_EXPIRED"
    successor = cli("lease", "acquire", device)["data"]["lease_id"]
    assert successor not in (lease, short_lease)
    cli("lease", "release", successor)
    return {**results, "owner_renewed": True, "expiry_ttl_seconds": 15, "reacquired_after_release_and_expiry": True}


def coloc02(nonce):
    require_guest(nonce)
    os.umask(0o077)
    report = {"ok": False, "phase": "guest-identity"}
    installed = False
    try:
        assert Path("/etc/debian_version").read_text().strip().split(".")[0] == "13"
        assert Path("/proc/1/comm").read_text().strip() == "systemd"
        report["systemd"] = call(["systemctl", "--version"]).stdout.decode().splitlines()[0]
        report["phase"] = "generated-plan"
        prepare_gateway_files()
        reviewed = coloc02_plan()
        assert no_ssh_clients()
        report["phase"] = "local-mock"
        Path("/etc/systemd/system", UNIT).write_text(manual_gateway_unit(forwarded=False))
        installed = True
        call(["systemctl", "daemon-reload"])
        call(["systemctl", "start", UNIT])
        ready()
        listener = call(["ss", "-H", "-ltn", "sport", "=", ":18765"]).stdout.decode().splitlines()
        assert len(listener) == 1 and listener[0].split()[3] == reviewed["endpoint"]
        report["phase"] = "authentication"
        auth = mcp_auth_status(18765)
        assert cli("status")["data"]["backend"] == "mock"
        mcp = cli("connect")["data"]
        assert mcp["mcp_compatible"] and mcp["tool_count"] > 0
        inventory = cli("devices", "list")["data"]
        assert len(inventory) == 1
        report["phase"] = "leases"
        leases = coloc02_leases()
        assert no_ssh_clients()
        assert {file.name for file in Path("/etc/systemd/system").glob("dutkit-*.service")} == {UNIT}
        assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == b""
        report["generated_coloc_02"] = {"verified": True, **reviewed, "ssh_tunnels": 0,
                                        "mcp_tool_count": mcp["tool_count"], "inventory_count": len(inventory),
                                        "mcp_auth_status": auth, "leases": leases}
        report["binary_sha256"] = {name: hashlib.sha256((FIXTURE / name).read_bytes()).hexdigest()
                                    for name in ("dutkit", "dutkitd")}
        report["ok"], report["phase"] = True, "complete"
    except Exception as error:
        report["error"] = type(error).__name__ + ": COLOC-02 guest assertion failed"
        if isinstance(error, CommandFailure):
            report["command_failure"] = {"executable": error.executable, "exit_code": error.status}
    finally:
        if installed:
            call(["systemctl", "stop", UNIT], expected=None)
    print(json.dumps(report))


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
        prepare_gateway_files()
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
        if (FIXTURE / "release-inputs").is_dir():
            product_release_switch(report)
        else:
            generated_transport(report)
        call(["systemctl", "stop", UNIT])
        if not (FIXTURE / "release-inputs").is_dir():
            component_logs_acceptance(report, help_text)
        report["phase"] = "fail-closed-startup"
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
    if len(sys.argv) == 3 and sys.argv[2] == "coloc02":
        coloc02(sys.argv[1])
    else:
        main()
