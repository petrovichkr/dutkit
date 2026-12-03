"""Fixture phases for the isolated three-guest LAN. Run only inside a marked VM."""
import hashlib
import json
import os
import re
import select
import shlex
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from guest import (
    ENV, FIXTURE, TRANSPORT_UNIT, UNIT, call, cli, forwarded_cli, forwarded_mcp_session, forwarded_mcp_tool, generated_file,
    install_fixture_packages, issue_second_tester, local_setup_arguments, manual_gateway_unit, mcp_lease_ttl,
    provision_mock_gateway, ready,
    require_guest, setup_pty, stop_generated_transport, transport_topology, tunnel_auth,
    validate_machine_exec_denial, validate_os_setup_review, wait_forwarded,
)

LAN = {
    "gateway": ("192.0.2.10", "52:54:00:da:00:10"),
    "compute": ("192.0.2.20", "52:54:00:da:00:20"),
    "workstation": ("192.0.2.30", "52:54:00:da:00:30"),
}
UNIT_PATH = Path("/etc/systemd/system") / TRANSPORT_UNIT
POLICY_PATH = Path("/etc/ssh/sshd_config.d/50-dutkit-vmlan.conf")
ROOT_TOPOLOGY = Path("/root/lan-topology.toml")
REVERSE_PROBE_PORT = 38866
LOCAL_FORWARD_PROBE_PORT = 38867
TUN_TEST_UNIT = 62
LEASE_RESTART_STATE = Path("/root/dutkit-lease-restart.json")


def allow_user(user):
    snippet = Path("/etc/ssh/sshd_config.d/00-fixture.conf")
    config = snippet.read_text()
    assert "AllowUsers root\n" in config
    snippet.write_text(config.replace("AllowUsers root\n", f"AllowUsers root {user}\n"))


def user(name, uid, shell):
    call(["groupadd", "--gid", str(uid), name])
    call(["useradd", "--uid", str(uid), "--gid", str(uid), "--create-home",
          "--password", "*", "--shell", shell, name])


def own(path, mode, owner=10001):
    path.chmod(mode)
    call(["chown", f"{owner}:{owner}", str(path)])


def write(path, data, mode, owner=0):
    path.write_bytes(data)
    own(path, mode, owner)


def ssh_ready():
    call(["/usr/sbin/sshd", "-t", "-f", "/etc/ssh/sshd_config"])
    call(["systemctl", "reload", "ssh.service"])


def prepare(role):
    ip, mac = LAN[role]
    interfaces = [path for path in Path("/sys/class/net").iterdir()
                  if (path / "address").read_text().strip() == mac]
    assert len(interfaces) == 1
    interface = interfaces[0].name
    call(["ip", "link", "set", interface, "up"])
    call(["ip", "addr", "add", f"{ip}/24", "dev", interface])
    route = json.loads(call(["ip", "-j", "route", "show", "dev", interface]).stdout)
    assert len(route) == 1 and route[0]["dst"] == "192.0.2.0/24"
    assert route[0]["prefsrc"] == ip and "gateway" not in route[0]
    user("dutkit", 10001, "/usr/sbin/nologin")
    own(FIXTURE, 0o700)
    for binary in ("dutkit", "dutkitd"):
        own(FIXTURE / binary, 0o700)
    topology = (transport_topology(compute_only=True)
                .replace('ssh_address = "127.0.0.1"', f'ssh_address = "{LAN["gateway"][0]}"', 1)
                .replace('ssh_address = "127.0.0.1"', f'ssh_address = "{LAN["compute"][0]}"', 1)
                .replace('ssh_address = "127.0.0.1"', f'ssh_address = "{LAN["workstation"][0]}"', 1))
    write(FIXTURE / "topology.toml", topology.encode(), 0o600, 10001)
    write(ROOT_TOPOLOGY, topology.encode(), 0o600)
    if role == "compute":
        home = Path("/home/dutkit")
        own(home, 0o700)
        ssh = home / ".ssh"
        ssh.mkdir()
        own(ssh, 0o700)
        call(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "synthetic-guest-transport",
              "-f", str(ssh / "vm_transport")], user=True)
    if role == "workstation":
        user("fixture_engineer", 10003, "/bin/sh")
        ssh = Path("/home/fixture_engineer/.ssh")
        ssh.mkdir()
        own(ssh, 0o700, 10003)
        call(["runuser", "-u", "fixture_engineer", "--", "ssh-keygen", "-q", "-t", "ed25519",
              "-N", "", "-C", "synthetic-lan-engineer", "-f", str(ssh / "interactive")])
    return {"role": role, "address": ip, "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
            "systemd": call(["systemctl", "--version"]).stdout.decode().splitlines()[0],
            "binary_sha256": {name: sha(FIXTURE / name) for name in ("dutkit", "dutkitd")}}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def start_gateway():
    plan = cli("setup", "--plan", "--topology", str(FIXTURE / "topology.toml"), "--host", "gateway")["data"]
    policy = generated_file(plan, "sshd/dutkit-vmlan-compute-transport.conf")
    assert b"MaxSessions 0\n" in policy and b"PermitOpen 127.0.0.1:18765\n" in policy
    assert not POLICY_PATH.exists()
    user("fixture_forward", 10002, "/usr/sbin/nologin")
    ssh = Path("/home/fixture_forward/.ssh")
    ssh.mkdir()
    own(ssh, 0o700, 10002)
    write(ssh / "authorized_keys", Path("/root/machine.pub").read_bytes(), 0o600, 10002)
    allow_user("fixture_forward")
    write(POLICY_PATH, policy, 0o644)
    ssh_ready()
    provision_mock_gateway()
    write(Path("/etc/systemd/system") / UNIT, manual_gateway_unit().encode(), 0o644)
    call(["systemctl", "daemon-reload"])
    call(["systemctl", "start", UNIT])
    ready()
    listeners = call(["ss", "-H", "-ltn", "sport", "=", ":18765"]).stdout.decode().splitlines()
    assert len(listeners) == 1 and listeners[0].split()[3] == "127.0.0.1:18765"
    return {"generated_policy_sha256": sha(POLICY_PATH), "gateway_loopback_only": True,
            "gateway_apply": False, "gateway_pid": call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.decode().strip()}


def start_compute(nonce):
    report = {}
    install_fixture_packages(report, nonce)
    write(Path("/home/dutkit/.ssh/known_hosts"), Path("/root/gateway-known-hosts").read_bytes(), 0o600, 10001)
    own(FIXTURE / "alice.token", 0o600)
    user("fixture_engineer", 10003, "/bin/sh")
    home = Path("/home/fixture_engineer")
    ssh = home / ".ssh"
    ssh.mkdir()
    own(ssh, 0o700, 10003)
    write(ssh / "authorized_keys", Path("/root/engineer.pub").read_bytes(), 0o600, 10003)
    write(home / "dutkit", (FIXTURE / "dutkit").read_bytes(), 0o700, 10003)
    write(home / "alice.token", (FIXTURE / "alice.token").read_bytes(), 0o600, 10003)
    allow_user("fixture_engineer")
    ssh_ready()
    plan = cli("setup", "--plan", "--topology", str(FIXTURE / "topology.toml"), "--host", "compute")["data"]
    # The offline plan has exactly one generated unit for the selected compute role.
    unit = generated_file(plan, "systemd/" + TRANSPORT_UNIT)
    assert b"HostKeyAlias=192.0.2.10" in unit and b"127.0.0.1:28765:127.0.0.1:18765" in unit
    assert not UNIT_PATH.exists() and not Path("/var/lib/dutkit-os-setup").exists()
    result = setup_pty(local_setup_arguments(ROOT_TOPOLOGY, "apply", start=True), approve=True)
    assert result.returncode == 0 and result.approval_sent
    validate_os_setup_review(json.loads(result.stdout)["data"]["os_setup"], unit, applied=True, start=True)
    assert UNIT_PATH.read_bytes() == unit
    assert call(["systemctl", "is-enabled", TRANSPORT_UNIT], expected=None).stdout == b"disabled\n"
    wait_forwarded(report)
    assert forwarded_cli("status")["backend"] == "mock"
    assert forwarded_cli("connect")["mcp_compatible"] is True
    listeners = call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout.decode().splitlines()
    assert len(listeners) == 1 and listeners[0].split()[3] == "127.0.0.1:28765"
    sockets = call(["ss", "-H", "-tn", "dst", LAN["gateway"][0], "dport", "=", ":22"]).stdout.splitlines()
    assert len(sockets) == 1 and b"192.0.2.20:" in sockets[0] and b"192.0.2.10:22" in sockets[0]
    denied = call(["ssh", "-F", "/dev/null", "-T", "-i", "/home/dutkit/.ssh/vm_transport",
                   "-o", "UserKnownHostsFile=/home/dutkit/.ssh/known_hosts",
                   "-o", "GlobalKnownHostsFile=/dev/null", "-o", "StrictHostKeyChecking=yes",
                   "-o", "HostKeyAlias=192.0.2.10", "-o", "IdentitiesOnly=yes",
                   "-o", "IdentityAgent=none", "-o", "BatchMode=yes", "-o", "ConnectTimeout=3",
                   "fixture_forward@192.0.2.10", "true"], expected=255, user=True)
    validate_machine_exec_denial(denied)
    return {"compute_product_apply": True, "generated_unit_sha256": sha(UNIT_PATH),
            "compute_loopback_only": True, "lan_ssh_established": True, "cli_status": "mock",
            "mcp_compatible": True, "machine_exec_exit": denied.returncode,
            "machine_exec_channel_rejected": True, "fixture_packages": report["fixture_packages"]}


def gateway_machine_ssh_settings():
    source, destination = LAN["compute"][0], LAN["gateway"][0]
    context = f"user=fixture_forward,addr={source},host={source},laddr={destination},lport=22"
    return call(["/usr/sbin/sshd", "-T", "-C", context]).stdout.splitlines()


def gateway_reverse_policy():
    settings = gateway_machine_ssh_settings()
    assert b"allowtcpforwarding local" in settings and b"permitlisten none" in settings
    assert b"permitopen 127.0.0.1:18765" in settings
    assert call(["ss", "-H", "-ltn", "sport", "=", f":{REVERSE_PROBE_PORT}"]).stdout == b""
    return {"allow_tcp_forwarding": "local", "permit_listen": "none", "reverse_listener_absent": True}


def gateway_local_forwarding_policy():
    settings = gateway_machine_ssh_settings()
    assert b"allowtcpforwarding local" in settings
    assert [line for line in settings if line.startswith(b"permitopen ")] == [b"permitopen 127.0.0.1:18765"]
    return {"allow_tcp_forwarding": "local", "permit_open": "127.0.0.1:18765"}


def compute_machine_target():
    plan = cli("setup", "--plan", "--topology", str(FIXTURE / "topology.toml"), "--host", "compute")["data"]
    step, = [step for step in plan["steps"] if step["kind"] == "ssh"]
    args = step["arguments"]
    target = args[-1]
    assert target == f"fixture_forward@{LAN['gateway'][0]}"
    return args[:args.index("-N")], target


def set_fixture_key_authorized(role, login, authorized):
    keys = Path(f"/home/{login}/.ssh/authorized_keys")
    backup = Path(f"/root/lan-{role}-authorized-keys-revoked")
    source, destination = (backup, keys) if authorized else (keys, backup)
    original = Path(f"/root/{role}.pub").read_bytes()
    assert not destination.exists() and source.read_bytes() == original
    os.replace(source, destination)
    assert not source.exists() and destination.read_bytes() == original
    return {"original_authorized_key_restored" if authorized else "authorized_key_removed": True}


def probe_revoked_compute_key():
    pid = running_unit_pid(TRANSPORT_UNIT)
    prefix, target = compute_machine_target()
    rejected = call(["ssh", "-o", "ControlPath=none", *prefix, target, "true"], expected=255, user=True)
    assert rejected.stdout == b"" and b"Permission denied (publickey)" in rejected.stderr
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    assert running_unit_pid(TRANSPORT_UNIT) == pid
    return {"new_ssh_exit": rejected.returncode, "new_ssh_publickey_denied": True,
            "existing_transport_pid_unchanged": True, "mcp_tool_count": connected["tool_count"]}


def check_revoked_compute_reconnect():
    wait_unit_journal(TRANSPORT_UNIT, b"Permission denied (publickey)", b"status=255/")
    assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == b""
    forwarded_cli("connect", expected=5)
    return {"reconnect_denied": True, "local_forward_listener": False, "connect_exit": 5}


def recover_compute_key():
    call(["systemctl", "restart", TRANSPORT_UNIT])
    wait_forwarded({})
    listener, = call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout.splitlines()
    assert listener.split()[3] == b"127.0.0.1:28765"
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    return {"mcp_tool_count": connected["tool_count"], "unit_sha256": sha(UNIT_PATH)}


def compute_reverse_denial():
    prefix, target = compute_machine_target()
    pid_command = ["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]
    original_pid = call(pid_command).stdout.strip()
    assert int(original_pid) > 0
    rejected = call(["ssh", *prefix, "-N", "-T", "-o", "ExitOnForwardFailure=yes",
                     "-R", f"127.0.0.1:{REVERSE_PROBE_PORT}:127.0.0.1:28765", target],
                    expected=255, user=True)
    assert rejected.stdout == b"" and b"remote port forwarding failed" in rejected.stderr
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    assert call(pid_command).stdout.strip() == original_pid
    return {"reverse_request_exit": rejected.returncode, "local_transport_pid_unchanged": True,
            "mcp_tool_count_after_rejection": connected["tool_count"]}


def gateway_sftp_policy():
    settings = gateway_machine_ssh_settings()
    assert b"maxsessions 0" in settings
    assert any(line.startswith(b"subsystem sftp ") for line in settings)
    return {"max_sessions": 0, "sftp_subsystem_configured": True}


def compute_sftp_denial():
    prefix, target = compute_machine_target()
    pid_command = ["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]
    original_pid = call(pid_command).stdout.strip()
    assert int(original_pid) > 0
    rejected = call(["ssh", *prefix, "-s", target, "sftp"], expected=255, user=True)
    validate_machine_exec_denial(rejected)
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    assert call(pid_command).stdout.strip() == original_pid
    return {"sftp_exit": rejected.returncode, "session_channel_rejected": True,
            "local_transport_pid_unchanged": True, "mcp_tool_count_after_rejection": connected["tool_count"]}


def gateway_session_policy(directive, field):
    settings = gateway_machine_ssh_settings()
    assert directive in settings and b"maxsessions 0" in settings
    return {field: False, "max_sessions": 0}


def compute_pty_denial():
    prefix, target = compute_machine_target()
    rejected = call(["ssh", *prefix, "-tt", target, "tty"], expected=255, user=True)
    validate_machine_exec_denial(rejected)
    return {"forced_pty_exit": rejected.returncode, "session_channel_rejected": True}


def forwarding_agent_denial(prefix, target):
    identity = prefix[prefix.index("-i") + 1]
    client = '''
ssh-add -q "$1"
shift
test -S "$SSH_AUTH_SOCK"
forward=ForwardAgent="$SSH_AUTH_SOCK"
ssh -G -o "$forward" "$@" | grep -Fx "forwardagent $SSH_AUTH_SOCK" >/dev/null
exec ssh -o "$forward" "$@" 'test -S "$SSH_AUTH_SOCK"'
'''
    result = call(["ssh-agent", "/bin/sh", "-ec", client, "dutkit-agent-fixture", identity,
                   *prefix, target], expected=255, user=True)
    validate_machine_exec_denial(result)
    return {"agent_forwarding_forced": True, "ssh_exit": result.returncode, "session_channel_rejected": True}


def forwarding_x11_denial(prefix, target):
    with socket.socket() as display:
        # A guest-only display endpoint; no workstation or host graphical session.
        display.bind(("127.0.0.1", 6062))
        display.listen()
        client = ["env", "DISPLAY=127.0.0.1:62.0", "ssh"]
        arguments = ["-X", *prefix, target]
        effective = call([*client, "-G", *arguments], user=True).stdout.splitlines()
        assert b"forwardx11 yes" in effective
        result = call([*client, *arguments, 'test -n "$DISPLAY"'], expected=255, user=True)
        validate_machine_exec_denial(result)
        assert not select.select([display], [], [], 0)[0]
    return {"x11_forwarding_forced": True, "ssh_exit": result.returncode,
            "session_channel_rejected": True, "display_connection_received": False}


def forwarding_tun_denial(prefix, target):
    interface = f"tun{TUN_TEST_UNIT}"
    call(["ip", "tuntap", "add", "dev", interface, "mode", "tun", "user", "10001"])
    try:
        result = call(["ssh", "-v", *prefix, "-N", "-T", "-o", "ExitOnForwardFailure=yes",
                       "-w", f"{TUN_TEST_UNIT}:{TUN_TEST_UNIT}", target], expected=255, user=True)
        assert result.stdout == b"" and f"Tunnel forwarding using interface {interface}".encode() in result.stderr
        assert b"Remote: Server has rejected tunnel device forwarding" in result.stderr
        assert b"Tunnel forwarding failed" in result.stderr
    finally:
        call(["ip", "tuntap", "del", "dev", interface, "mode", "tun"])
    return {"local_tun_opened": True, "server_rejected_tun": True, "ssh_exit": result.returncode}


def verify_test_tun_absent(field):
    interfaces = json.loads(call(["ip", "-j", "link", "show"]).stdout)
    assert f"tun{TUN_TEST_UNIT}" not in {interface["ifname"] for interface in interfaces}
    return {field: True}


def forwarding_local_port_denial(prefix, target):
    endpoint = ("127.0.0.1", LOCAL_FORWARD_PROBE_PORT)
    listeners = ["ss", "-H", "-ltn", "sport", "=", f":{LOCAL_FORWARD_PROBE_PORT}"]
    assert not call(listeners).stdout
    command = ["ssh", "-o", "ControlPath=none", *prefix, "-N", "-T", "-o", "ExitOnForwardFailure=yes",
               "-L", f"{endpoint[0]}:{endpoint[1]}:127.0.0.1:22", target]
    with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
        command, env=ENV, user=10001, group=10001, extra_groups=[],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=diagnostics,
    ) as ssh:
        try:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and ssh.poll() is None:
                try:
                    connection = socket.create_connection(endpoint, timeout=1)
                except ConnectionRefusedError:
                    time.sleep(0.1)
                    continue
                with connection:
                    connection.settimeout(3)
                    assert connection.recv(256) == b""
                break
            else:
                raise RuntimeError("temporary local forward did not open")
            assert ssh.poll() is None
        finally:
            if ssh.poll() is None:
                ssh.terminate()
                try:
                    ssh.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    ssh.kill()
                    ssh.wait(timeout=3)
        diagnostics.seek(0)
        assert b"open failed: administratively prohibited" in diagnostics.read()
    assert not call(listeners).stdout
    return {"unapproved_destination": "127.0.0.1:22", "local_listener_opened": True,
            "direct_tcpip_denied": True, "temporary_listener_removed": True}


def compute_forwarding_denial(probe):
    pid_command = ["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]
    original_pid = call(pid_command).stdout.strip()
    assert int(original_pid) > 0
    denied = probe(*compute_machine_target())
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    assert call(pid_command).stdout.strip() == original_pid
    return {**denied, "local_transport_pid_unchanged": True, "mcp_tool_count_after_rejection": connected["tool_count"]}


def wait_unit_journal(unit, *messages):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        journal = call(["journalctl", "--unit", unit, "-n", "40", "--no-pager", "-o", "cat"]).stdout
        if all(message in journal for message in messages):
            return
        time.sleep(0.1)
    raise RuntimeError("generated unit did not log the expected SSH failure")


def transport_host_key_mismatch(unit, address, alternate_key):
    unit_path = Path("/etc/systemd/system", unit)
    pin_path = Path("/home/dutkit/.ssh/known_hosts")
    original_pin = pin_path.read_bytes()
    host, key_type, key_body, *_ = original_pin.split()
    alternate_type, alternate_body, *_ = alternate_key.read_bytes().split()
    assert len(original_pin.splitlines()) == 1 and host == address.encode()
    assert key_type == alternate_type == b"ssh-ed25519" and key_body != alternate_body
    wrong_pin = b" ".join((host, alternate_type, alternate_body)) + b"\n"
    unit_digest = sha(unit_path)
    sockets = ["ss", "-H", "-ltn", "sport", "=", ":28765"]
    before = forwarded_cli("connect")
    assert before["mcp_compatible"] and before["tool_count"] > 0
    call(["systemctl", "stop", unit])
    try:
        write(pin_path, wrong_pin, 0o600, 10001)
        call(["systemctl", "start", unit])
        wait_unit_journal(unit, b"REMOTE HOST IDENTIFICATION HAS CHANGED!", b"Host key verification failed")
        assert call(sockets).stdout == b""
        forwarded_cli("connect", expected=5)
        assert pin_path.read_bytes() == wrong_pin
    finally:
        # Stop any scheduled systemd restart before putting the correct pin back.
        try:
            call(["systemctl", "stop", unit])
        finally:
            write(pin_path, original_pin, 0o600, 10001)
    call(["systemctl", "start", unit])
    wait_forwarded({})
    listener, = call(sockets).stdout.splitlines()
    assert listener.split()[3] == b"127.0.0.1:28765"
    after = forwarded_cli("connect")
    assert after["mcp_compatible"] and after["tool_count"] == before["tool_count"]
    assert sha(unit_path) == unit_digest and pin_path.read_bytes() == original_pin
    return {"verified": True, "ssh_rejection": "host-key-mismatch", "local_forward_during_mismatch": False,
            "connect_exit_during_mismatch": 5, "automatic_pin_replacement": False,
            "original_pin_restored": True, "generated_unit_unchanged": True,
            "mcp_tool_count_before": before["tool_count"], "mcp_tool_count_after": after["tool_count"]}


def gateway_host_key_mismatch():
    manifest = Path("/var/lib/dutkit-os-setup/manifest.json")
    digest = sha(manifest)
    evidence = transport_host_key_mismatch(TRANSPORT_UNIT, LAN["gateway"][0], Path("/root/mismatched-gateway.pub"))
    assert sha(manifest) == digest
    return {**evidence, "ownership_manifest_unchanged": True}


def transport_wrong_client_key(unit, key_path):
    unit_path = Path("/etc/systemd/system", unit)
    pin_path = key_path.with_name("known_hosts")
    sockets = ["ss", "-H", "-ltn", "sport", "=", ":28765"]
    unit_digest, pin_digest = sha(unit_path), sha(pin_path)
    original_public = call(["ssh-keygen", "-y", "-f", str(key_path)], user=True).stdout.split()[:2]
    original_inode = key_path.stat().st_ino
    before = forwarded_cli("connect")
    assert before["mcp_compatible"] and before["tool_count"] > 0
    with tempfile.TemporaryDirectory(prefix="wrong-key-", dir=key_path.parent) as directory:
        backup = Path(directory, "original")
        alternate = Path(directory, "alternate")
        call(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "synthetic-unauthorized", "-f", str(alternate)])
        alternate_public = alternate.with_suffix(".pub").read_bytes().split()[:2]
        assert original_public[0] == alternate_public[0] == b"ssh-ed25519" and original_public != alternate_public
        own(alternate, 0o600)
        call(["systemctl", "stop", unit])
        os.replace(key_path, backup)
        try:
            os.replace(alternate, key_path)
            assert call(["ssh-keygen", "-y", "-f", str(key_path)], user=True).stdout.split()[:2] == alternate_public
            call(["systemctl", "start", unit])
            wait_unit_journal(unit, b"Permission denied (publickey)", b"status=255/")
            assert call(sockets).stdout == b""
            forwarded_cli("connect", expected=5)
        finally:
            try:
                # Prevent a pending retry from racing the identity replacement.
                call(["systemctl", "stop", unit])
            finally:
                os.replace(backup, key_path)
    assert key_path.stat().st_ino == original_inode
    assert call(["ssh-keygen", "-y", "-f", str(key_path)], user=True).stdout.split()[:2] == original_public
    call(["systemctl", "start", unit])
    wait_forwarded({})
    listener, = call(sockets).stdout.splitlines()
    assert listener.split()[3] == b"127.0.0.1:28765"
    after = forwarded_cli("connect")
    assert after["mcp_compatible"] and after["tool_count"] == before["tool_count"]
    assert sha(unit_path) == unit_digest and sha(pin_path) == pin_digest
    return {"verified": True, "ssh_rejection": "publickey-authentication", "ssh_exit": 255,
            "local_forward_with_wrong_key": False, "connect_exit_with_wrong_key": 5,
            "original_identity_restored": True, "generated_unit_and_host_pin_unchanged": True,
            "mcp_tool_count_before": before["tool_count"], "mcp_tool_count_after": after["tool_count"]}


def compute_wrong_client_key():
    manifest = Path("/var/lib/dutkit-os-setup/manifest.json")
    digest = sha(manifest)
    evidence = transport_wrong_client_key(TRANSPORT_UNIT, Path("/home/dutkit/.ssh/vm_transport"))
    assert sha(manifest) == digest
    return {**evidence, "ownership_manifest_unchanged": True}


def check_conflict_listener(process):
    assert process.poll() is None
    with socket.create_connection(("127.0.0.1", 28765), timeout=2) as connection:
        with connection.makefile("rb") as stream:
            assert stream.readline(64) == b"dutkit-port-fixture\n"
    row, = call(["ss", "-H", "-ltnp", "sport", "=", ":28765"]).stdout.splitlines()
    assert row.split()[3] == b"127.0.0.1:28765" and f"pid={process.pid},".encode() in row


def transport_local_port_conflict(unit):
    unit_path = Path("/etc/systemd/system", unit)
    unit_digest = sha(unit_path)
    sockets = ["ss", "-H", "-ltn", "sport", "=", ":28765"]
    before = forwarded_cli("connect")
    assert before["mcp_compatible"] and before["tool_count"] > 0
    call(["systemctl", "stop", unit])
    assert call(sockets).stdout == b""
    serve = '''import socket
with socket.socket() as listener:
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 28765))
    listener.listen()
    print("ready", flush=True)
    while True:
        client, _ = listener.accept()
        with client:
            client.sendall(b"dutkit-port-fixture\\n")
'''
    with subprocess.Popen([sys.executable, "-c", serve], user=10001, group=10001, extra_groups=[],
                          env=ENV, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as foreign:
        try:
            assert select.select([foreign.stdout], [], [], 5)[0] and foreign.stdout.readline() == b"ready\n"
            check_conflict_listener(foreign)
            call(["systemctl", "start", unit])
            wait_unit_journal(unit, b"Address already in use", b"Could not request local forwarding", b"status=255/")
            check_conflict_listener(foreign)
        finally:
            try:
                # Prevent a pending automatic restart from claiming the port as it is released.
                call(["systemctl", "stop", unit])
            finally:
                foreign.terminate()
                try:
                    foreign.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    foreign.kill()
                    foreign.wait(timeout=5)
    assert call(sockets).stdout == b""
    call(["systemctl", "start", unit])
    wait_forwarded({})
    listener, = call(sockets).stdout.splitlines()
    assert listener.split()[3] == b"127.0.0.1:28765"
    after = forwarded_cli("connect")
    assert after["mcp_compatible"] and after["tool_count"] == before["tool_count"]
    assert sha(unit_path) == unit_digest
    return {"verified": True, "ssh_failure": "address-in-use", "ssh_exit": 255,
            "foreign_listener_preserved": True, "generated_unit_unchanged": True,
            "mcp_tool_count_before": before["tool_count"], "mcp_tool_count_after": after["tool_count"]}


def compute_local_port_conflict():
    manifest = Path("/var/lib/dutkit-os-setup/manifest.json")
    digest = sha(manifest)
    evidence = transport_local_port_conflict(TRANSPORT_UNIT)
    assert sha(manifest) == digest
    return {**evidence, "ownership_manifest_unchanged": True}


def repeat_stopped():
    unit = UNIT_PATH.read_bytes()
    paths = (UNIT_PATH, Path("/var/lib/dutkit-os-setup/manifest.json"))
    def stamps():
        return [(path.stat().st_ino, path.stat().st_mtime_ns, sha(path)) for path in paths]
    before = stamps()
    stop_generated_transport()
    forwarded_cli("connect", expected=5)
    result = setup_pty(local_setup_arguments(ROOT_TOPOLOGY, "apply"), approve=True)
    assert result.returncode == 0
    review = validate_os_setup_review(json.loads(result.stdout)["data"]["os_setup"], unit, applied=True)
    assert review["noop"] and not review["actions"] and stamps() == before
    assert call(["systemctl", "is-active", TRANSPORT_UNIT], expected=3).stdout == b"inactive\n"
    assert call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout == b""
    forwarded_cli("connect", expected=5)
    return {"repeat_noop": True, "manual_stop_preserved": True,
            "files_unchanged": True, "mcp_unreachable_after_stop": True}


def workstation_arguments():
    plan = cli("setup", "--plan", "--topology", str(FIXTURE / "topology.toml"), "--host", "workstation")["data"]
    steps = [step for step in plan["steps"] if step["kind"] == "ssh"]
    assert len(steps) == 1
    step = steps[0]
    assert step["initiator"] == "workstation" and step["target"] == "compute"
    assert step["interactive"] and step["jump"] is None and not step["forwards"]
    args = step["arguments"]
    assert args[-1] == "fixture_engineer@192.0.2.20" and args[args.index("-p") + 1] == "22"
    assert args[args.index("-i") + 1] == "/home/fixture_engineer/.ssh/interactive"
    return args


def probe_revoked_engineer_key():
    rejected = call(["runuser", "-u", "fixture_engineer", "--", "ssh", "-o", "ControlPath=none",
                     *workstation_arguments(), "true"], expected=255)
    reason = b"fixture_engineer@192.0.2.20: Permission denied (publickey)"
    assert rejected.stdout == b"" and reason in rejected.stderr
    return {"new_ssh_exit": rejected.returncode, "new_ssh_publickey_denied": True}


def engineer_continuity(command, user_name):
    remote = r'''set -eu
host=$(hostname)
uid=$(id -u)
while IFS= read -r request; do
    test "$request" = probe
    rc=0
    result=$(~/dutkit --endpoint http://127.0.0.1:28765 --token-file ~/alice.token \
        --timeout 2 --output json connect) || rc=$?
    printf '%s\t%s\t%s\t%s\t%s\n' "$$" "$host" "$uid" "$rc" "$result"
done
'''
    args = ["runuser", "-u", user_name, "--", *command, remote]
    os.execvpe(args[0], args, ENV)


def compute_transport(action):
    call(["systemctl", action, TRANSPORT_UNIT])
    active = action == "start"
    state = "active" if active else "inactive"
    status = call(["systemctl", "is-active", TRANSPORT_UNIT], expected=0 if active else 3)
    assert status.stdout.decode().strip() == state
    if active:
        wait_forwarded({})
    listeners = call(["ss", "-H", "-ltn", "sport", "=", ":28765"]).stdout.splitlines()
    assert [row.split()[3] for row in listeners] == ([b"127.0.0.1:28765"] if active else [])
    return {"transport_unit_state": state, "local_forward_listener": active}


def running_unit_pid(unit):
    pid = int(call(["systemctl", "show", "-p", "MainPID", "--value", unit]).stdout.strip())
    assert pid > 0
    return pid


def mcp_acquire_before_restart(compute_unit):
    assert not LEASE_RESTART_STATE.exists()
    ttl = 120
    device = "bench-uart-01"
    token = (FIXTURE / "alice.token").read_text().strip()
    compute_pid = running_unit_pid(compute_unit)
    with forwarded_mcp_session(token, close=False) as (_, request):
        started = time.monotonic()
        lease = forwarded_mcp_tool(request, "lab_acquire", {"device_id": device, "ttl_seconds": ttl})
        assert device in lease["members"] and 0 < lease["expires_in_ms"] <= ttl * 1000
    # Keep the live MCP session and lease for the daemon restart. IDs stay in this guest.
    state = {"lease": lease, "device": device, "earliest_expiry": started + ttl, "compute_pid": compute_pid}
    write(LEASE_RESTART_STATE, json.dumps(state).encode(), 0o600)
    return {"transport": "mcp-tools-call", "original_ttl_seconds": ttl}


def restart_mock_daemon():
    database = FIXTURE / "runtime/runtime.sqlite"
    original = database.stat()
    daemon_pid = running_unit_pid(UNIT)
    call(["systemctl", "restart", UNIT])
    ready()
    assert running_unit_pid(UNIT) != daemon_pid
    current = database.stat()
    assert (original.st_dev, original.st_ino) == (current.st_dev, current.st_ino)
    return {"mock_daemon_pid_changed": True, "same_runtime_database_inode": True}


def mcp_verify_after_restart(compute_unit):
    state = json.loads(LEASE_RESTART_STATE.read_bytes())
    original = state["lease"]
    token = (FIXTURE / "alice.token").read_text().strip()
    assert running_unit_pid(compute_unit) == state["compute_pid"]
    with forwarded_mcp_session(token) as (_, request):
        rejected = forwarded_mcp_tool(request, "lab_renew", {"lease_id": original["lease_id"], "ttl_seconds": 120},
                                       error="LEASE_EXPIRED")
        # The old lease must be rejected before it could have naturally expired.
        assert time.monotonic() < state["earliest_expiry"]
        successor = forwarded_mcp_tool(request, "lab_acquire", {"device_id": state["device"]})
        assert successor["lease_id"] != original["lease_id"] and successor["group_id"] == original["group_id"]
        assert successor["members"] == original["members"] and successor["expires_in_ms"] > 0
        forwarded_mcp_tool(request, "lab_release", {"lease_id": successor["lease_id"]})
    LEASE_RESTART_STATE.unlink()
    return {"old_lease_renewal": rejected, "rejected_before_original_ttl": True, "compute_ssh_pid_unchanged": True,
            "successor_is_new_same_group": True, "successor_released": True}


def workstation_connect(stopped=False, request_pty=False):
    host_key = Path("/root/compute-known-hosts")
    known_hosts = Path("/home/fixture_engineer/.ssh/known_hosts")
    if not stopped:
        write(known_hosts, host_key.read_bytes(), 0o600, 10003)
    args = workstation_arguments()
    client = "~/dutkit --endpoint http://127.0.0.1:28765 --token-file ~/alice.token --output json"
    remote = f"""set -e; printf '%s\\n' "$SSH_CONNECTION"; id -u; hostname; {client} connect"""
    if not stopped:
        remote += f"; {client} devices list"
    pty_evidence = {}
    if request_pty:
        args = ["-tt", *args]
        remote = "set -e; test -t 0; test -t 1; test -t 2; tty; " + remote
    result = call(["runuser", "-u", "fixture_engineer", "--", "ssh", *args, remote],
                  expected=5 if stopped else 0)
    output = result.stdout.decode().splitlines()
    if request_pty:
        assert re.fullmatch(r"/dev/pts/\d+", output.pop(0))
        pty_evidence = {"engineer_pty_allocated": True, "engineer_pty_device_class": "devpts"}
    connection, uid, hostname, *responses = output
    source, source_port, destination, port = connection.split()
    assert source == LAN["workstation"][0] and 0 < int(source_port) <= 65535
    assert destination == LAN["compute"][0] and port == "22"
    assert uid == "10003" and hostname == "dutkit-compute"
    report = {"generated_engineer_argv": True, "source": source, "destination": f"{destination}:{port}",
              "compute_engineer_uid": int(uid), **pty_evidence}
    if stopped:
        assert not responses
        report["mcp_unreachable_exit"] = result.returncode
    else:
        connected, inventory = map(json.loads, responses)
        assert connected["ok"] and connected["data"]["mcp_compatible"]
        assert connected["data"]["tool_count"] > 0
        assert inventory["ok"] and len(inventory["data"]) == 1
        report.update(mcp_compatible=True, mcp_tool_count=connected["data"]["tool_count"],
                      inventory_count=len(inventory["data"]))
    return report


TMUX = ["tmux", "-L", "dutkit-vm", "-f", "/dev/null"]
TMUX_SESSION = "dutkit-engineer"
TMUX_MARKER = "set-before-ssh-disconnect"


def engineer_tmux(command, user_name, action):
    remote = shlex.join([*TMUX, action, "-s" if action == "new-session" else "-t", TMUX_SESSION])
    args = ["runuser", "-u", user_name, "--", command[0], "-tt", *command[1:], remote]
    os.execvpe(args[0], args, {**ENV, "TERM": "xterm"})


def tmux_on_compute(*args, expected=0):
    return call(["runuser", "-u", "fixture_engineer", "--", *TMUX, *args], expected=expected)


def tmux_state(attached, seed=False):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        clients = tmux_on_compute("list-clients", "-t", TMUX_SESSION, "-F", "#{client_pid}", expected=None)
        pids = clients.stdout.splitlines()
        if clients.returncode == 0 and len(pids) == int(attached):
            break
        time.sleep(0.1)
    else:
        raise RuntimeError("tmux client presence did not reach expected state")
    if seed:
        tmux_on_compute("set-option", "-t", TMUX_SESSION, "@dutkit-proof", TMUX_MARKER)
    marker = tmux_on_compute("show-options", "-v", "-t", TMUX_SESSION, "@dutkit-proof").stdout.decode().strip()
    pane = tmux_on_compute("list-panes", "-t", TMUX_SESSION, "-F", "#{pane_pid}").stdout.splitlines()
    assert len(pane) == 1 and int(pane[0]) > 0 and marker == TMUX_MARKER
    return {"pane_pid": int(pane[0]), "client_pid": int(pids[0]) if attached else None, "marker_preserved": True}


def drop_ssh_connection(*endpoints):
    match = ["state", "established", "sport", "=", ":22", *endpoints]
    before = call(["ss", "-Htn", *match]).stdout.splitlines()
    assert len(before) == 1
    call(["ss", "-Ktn", *match])
    assert call(["ss", "-Htn", *match]).stdout == b""
    return {"connection_closed": True}


def compute_mcp_during_engineer_outage():
    detached = tmux_state(attached=False)
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    return {**detached, "mcp_tool_count": connected["tool_count"]}


def drop_lan_engineer_ssh():
    pid_command = ["systemctl", "show", "-p", "MainPID", "--value", TRANSPORT_UNIT]
    original_pid = call(pid_command).stdout.strip()
    assert int(original_pid) > 0
    dropped = drop_ssh_connection("src", LAN["compute"][0], "dst", LAN["workstation"][0])
    assert call(pid_command).stdout.strip() == original_pid
    return {**dropped, "local_transport_pid_unchanged": True,
            "tmux_version": call(["tmux", "-V"]).stdout.decode().strip()}


def main():
    os.umask(0o077)
    nonce, phase = sys.argv[1:]
    require_guest(nonce)
    assert Path("/etc/debian_version").read_text().split(".")[0] == "13"
    assert Path("/proc/1/comm").read_text().strip() == "systemd"
    if phase == "engineer-continuity":
        engineer_continuity(["ssh", *workstation_arguments()], "fixture_engineer")
    if phase in ("tmux-new", "tmux-attach"):
        engineer_tmux(["ssh", *workstation_arguments()], "fixture_engineer",
                      "new-session" if phase == "tmux-new" else "attach-session")
    if phase in LAN:
        result = prepare(phase)
    else:
        result = {"gateway-start": start_gateway, "compute-start": lambda: start_compute(nonce),
                  "gateway-reverse-policy": gateway_reverse_policy,
                  "compute-reverse-denial": compute_reverse_denial,
                  "gateway-local-forwarding-policy": gateway_local_forwarding_policy,
                  "compute-local-forwarding-denial": lambda: compute_forwarding_denial(forwarding_local_port_denial),
                  "gateway-sftp-policy": gateway_sftp_policy,
                  "compute-sftp-denial": compute_sftp_denial,
                  "gateway-pty-policy": lambda: gateway_session_policy(b"permittty no", "permit_tty"),
                  "compute-pty-denial": compute_pty_denial,
                  "gateway-agent-policy": lambda: gateway_session_policy(b"allowagentforwarding no",
                                                                         "allow_agent_forwarding"),
                  "compute-agent-denial": lambda: compute_forwarding_denial(forwarding_agent_denial),
                  "gateway-x11-policy": lambda: gateway_session_policy(b"x11forwarding no", "x11_forwarding"),
                  "compute-x11-denial": lambda: compute_forwarding_denial(forwarding_x11_denial),
                  "gateway-tun-policy": lambda: gateway_session_policy(b"permittunnel no", "permit_tunnel"),
                  "compute-tun-denial": lambda: compute_forwarding_denial(forwarding_tun_denial),
                  "gateway-no-test-tun": lambda: verify_test_tun_absent("gateway_test_tun_absent"),
                  "workstation-pty": lambda: workstation_connect(request_pty=True),
                  "gateway-host-key-mismatch": gateway_host_key_mismatch,
                  "wrong-client-key": compute_wrong_client_key,
                  "revoke-compute-key": lambda: set_fixture_key_authorized("machine", "fixture_forward", False),
                  "probe-revoked-compute-key": probe_revoked_compute_key,
                  "drop-compute-ssh": lambda: drop_ssh_connection(
                      "src", LAN["gateway"][0], "dst", LAN["compute"][0]),
                  "check-revoked-compute-reconnect": check_revoked_compute_reconnect,
                  "restore-compute-key": lambda: set_fixture_key_authorized("machine", "fixture_forward", True),
                  "recover-compute-key": recover_compute_key,
                  "revoke-engineer-key": lambda: set_fixture_key_authorized("engineer", "fixture_engineer", False),
                  "restore-engineer-key": lambda: set_fixture_key_authorized("engineer", "fixture_engineer", True),
                  "probe-revoked-engineer-key": probe_revoked_engineer_key,
                  "local-port-conflict": compute_local_port_conflict,
                  "tunnel-auth": tunnel_auth,
                  "issue-second-tester": issue_second_tester,
                  "mcp-lease-ttl": mcp_lease_ttl,
                  "mcp-acquire-before-restart": lambda: mcp_acquire_before_restart(TRANSPORT_UNIT),
                  "mock-daemon-restart": restart_mock_daemon,
                  "mcp-verify-after-restart": lambda: mcp_verify_after_restart(TRANSPORT_UNIT),
                  "compute-transport-stop": lambda: compute_transport("stop"),
                  "compute-transport-start": lambda: compute_transport("start"),
                  "drop-lan-engineer-ssh": drop_lan_engineer_ssh,
                  "tmux-initial": lambda: tmux_state(attached=True, seed=True),
                  "tmux-still-attached": lambda: tmux_state(attached=True),
                  "compute-mcp-during-engineer-outage": compute_mcp_during_engineer_outage,
                  "tmux-reattached": lambda: tmux_state(attached=True),
                  "tmux-detach": lambda: {"detached": tmux_on_compute("detach-client", "-s", TMUX_SESSION).returncode == 0},
                  "compute-stop-repeat": repeat_stopped,
                  "workstation-connect": workstation_connect,
                  "workstation-after-stop": lambda: workstation_connect(stopped=True),
                  "gateway-still-running": lambda: {
                      "gateway_pid": call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.decode().strip(),
                      "healthy": cli("health")["data"]["backend"] == "mock",
                  }}[phase]()
    print(json.dumps(result))


if __name__ == "__main__":
    main()
