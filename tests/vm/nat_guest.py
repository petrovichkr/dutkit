"""Generated NAT acceptance; network mutations require a nonce-guarded guest."""
from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import re
import select
import shlex
import socket
import stat
import subprocess
import sys
import tempfile
import time

from guest import (ENV, FIXTURE, UNIT, call, cli, forwarded_cli, generated_file, install_fixture_packages,
                   manual_gateway_unit, mcp_auth_status, provision_mock_gateway, ready, require_guest,
                   validate_machine_exec_denial, wait_forwarded)
from lan_guest import allow_user, own, sha, ssh_ready, user, write

BASTION_IP = "192.0.2.10"
REVERSE_MCP = 38765
REVERSE_SSH = 28222
UNAPPROVED_REVERSE = 38866
TUN_TEST_UNIT = 62
NAT03_COMPUTE_UNIT = "dutkit-nat03-compute-bastion.service"
NAT03_GATEWAY_UNIT = "dutkit-nat03-gateway-bastion.service"
LEASE_RESTART_STATE = Path("/root/dutkit-nat03-lease-restart.json")
# Private endpoint, router inside, router public, VM NICs (endpoint and router).
LINKS = {
    "gateway": ("10.71.1.2", "10.71.1.1", "192.0.2.11", "52:54:00:da:01:02", "52:54:00:da:01:01"),
    "compute": ("10.71.2.2", "10.71.2.1", "192.0.2.12", "52:54:00:da:02:02", "52:54:00:da:02:01"),
    "workstation": ("10.71.3.2", "10.71.3.1", "192.0.2.13", "52:54:00:da:03:02", "52:54:00:da:03:01"),
}
ACCESS = (
    ("gateway-bastion", "gateway", "bastion", "gateway_forward"),
    ("compute-bastion", "compute", "bastion", "compute_forward"),
)
WORKSTATION = {"nat01": "gateway", "nat02": "compute", "nat03": "workstation",
               "coloc01": "workstation", "coloc03": "workstation"}
GATEWAY = {"coloc01": "compute", "coloc03": "bastion"}
PACKAGES = Path("/root/dutkit-vm-nat-packages")
PACKAGE_FILE = re.compile(r"([a-z0-9][a-z0-9+.-]+)_[a-zA-Z0-9.+~:%-]{1,120}_(amd64|all)\.deb")


def accesses(case):
    workstation = WORKSTATION[case]
    machine = ACCESS[1:] if case in GATEWAY else ACCESS
    if workstation == "compute":
        return machine
    return (*machine, ("workstation-bastion", workstation, "bastion", "workstation_forward"),
            ("engineer-compute", workstation, "compute", "fixture_engineer"))


def private_links(case):
    return {role: link for role, link in LINKS.items()
            if (role != "workstation" or WORKSTATION[case] == role)
            and (role != "gateway" or case not in GATEWAY)}


def roles(case, role):
    if role == GATEWAY.get(case):
        return [role, "gateway"]
    return [role, "workstation"] if role != "workstation" and role == WORKSTATION[case] else [role]


def topology(case="nat01"):
    hosts = [{"id": role, "roles": roles(case, role),
              "ssh_address": address, "ssh_port": 22, "user": "dutkit", "uid": 10001}
             for role, address in [(role, link[0]) for role, link in private_links(case).items()]
             + [("bastion", BASTION_IP)]]
    ssh_access = [{"id": name, "initiator": source, "target": target, "user": login,
                   "key_file": f"/home/dutkit/.ssh/{name}",
                   "known_hosts_file": "/home/dutkit/.ssh/known_hosts"}
                  for name, source, target, login in accesses(case)]
    route = {"id": case, "mode": "nat", "gateway": GATEWAY.get(case, "gateway"), "compute": "compute",
             "workstation": WORKSTATION[case], "bastion": "bastion", "mcp_port": 18765, "agent_port": 28765,
             "bastion_mcp_port": REVERSE_MCP, "bastion_ssh_port": REVERSE_SSH,
             "machine_access": "compute-bastion"}
    if case not in GATEWAY:
        route["gateway_access"] = "gateway-bastion"
    if WORKSTATION[case] != "compute":
        route.update(jump_access="workstation-bastion", engineer_access="engineer-compute")
    return "schema_version = 1\n" + "".join(
        f"\n[[{section}]]\n" + "".join(f"{key} = {json.dumps(value)}\n" for key, value in row.items())
        for section, rows in (("hosts", hosts), ("ssh_access", ssh_access), ("routes", [route])) for row in rows
    )


def interface(mac):
    matches = [p.name for p in Path("/sys/class/net").iterdir()
               if (p / "address").read_text().strip() == mac]
    assert len(matches) == 1
    return matches[0]


def ip(*args):
    return call(["ip", *args])


def prepare(case, role):
    user("dutkit", 10001, "/usr/sbin/nologin")
    own(FIXTURE, 0o700)
    home = Path("/home/dutkit")
    own(home, 0o700)
    ssh = home / ".ssh"
    ssh.mkdir()
    own(ssh, 0o700)
    for binary in ("dutkit", "dutkitd"):
        own(FIXTURE / binary, 0o700)
    write(FIXTURE / "topology.toml", topology(case).encode(), 0o600, 10001)
    if role in LINKS:
        address, inside, _, mac, _ = LINKS[role]
        device = interface(mac)
        ip("link", "set", device, "up")
        ip("addr", "add", address + "/24", "dev", device)
        # Only the public bastion subnet uses this link. QEMU management is separate.
        ip("route", "add", "192.0.2.0/24", "via", inside, "dev", device)
        selected, = json.loads(ip("-j", "route", "get", BASTION_IP).stdout)
        assert selected["gateway"] == inside and selected["prefsrc"] == address
    for name, source, _, _ in accesses(case):
        if source == role:
            call(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "synthetic-nat-transport",
                  "-f", str(ssh / name)], user=True)
    return {"role": role, "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
            "binary_sha256": {name: sha(FIXTURE / name) for name in ("dutkit", "dutkitd")}}


def install_nft():
    directory = PACKAGES.lstat()
    assert stat.S_ISDIR(directory.st_mode) and directory.st_uid == 0 and stat.S_IMODE(directory.st_mode) == 0o700
    index = PACKAGES / "index.json"
    assert index.stat().st_size <= 16_384 and stat.S_ISREG(index.lstat().st_mode)
    expected = json.loads(index.read_bytes())
    assert 0 < len(expected) <= 24
    assert {path.name for path in PACKAGES.iterdir()} == set(expected) | {"index.json"}
    missing, names = [], set()
    total = 0
    assert call(["dpkg", "--audit"]).stdout == b""
    for filename, digest in sorted(expected.items()):
        package, arch = PACKAGE_FILE.fullmatch(filename).groups()
        assert package not in names
        names.add(package)
        path = PACKAGES / filename
        metadata = path.lstat()
        assert stat.S_ISREG(metadata.st_mode) and metadata.st_uid == 0 and metadata.st_nlink == 1
        assert stat.S_IMODE(metadata.st_mode) == 0o600 and 0 < metadata.st_size <= 16 * 1024**2
        total += metadata.st_size
        assert total <= 64 * 1024**2 and sha(path) == digest
        assert call(["dpkg-deb", "-f", str(path), "Package"]).stdout.decode().strip() == package
        assert call(["dpkg-deb", "-f", str(path), "Architecture"]).stdout.decode().strip() == arch
        status = call(["dpkg-query", "-W", "-f=${db:Status-Status}\\n", package], expected=None)
        if status.returncode or status.stdout != b"installed\n":
            missing.append(path)
    assert "nftables" in names
    if missing:
        call(["dpkg", "--unpack", *map(str, missing)])
        call(["dpkg", "--configure", "--pending"])
    assert call(["dpkg", "--audit"]).stdout == b""
    call(["nft", "--version"])
    return expected


def namespace(role, *args):
    return call(["ip", "netns", "exec", f"dk-{role}", *args])


def configure_routers(case):
    hashes = install_nft()
    ip("link", "add", "dk-public", "type", "bridge")
    ip("addr", "add", BASTION_IP + "/24", "dev", "dk-public")
    ip("link", "set", "dk-public", "up")
    for role, (_, inside, public, _, mac) in private_links(case).items():
        name, uplink = f"dk-{role}", f"pub-{role}"
        device = interface(mac)
        ip("netns", "add", name)
        ip("link", "set", device, "netns", name)
        ip("link", "add", uplink, "type", "veth", "peer", "name", "outside", "netns", name)
        ip("link", "set", uplink, "master", "dk-public")
        ip("link", "set", uplink, "up")
        namespace(role, "ip", "link", "set", "lo", "up")
        namespace(role, "ip", "link", "set", device, "name", "inside")
        for iface, address in (("inside", inside), ("outside", public)):
            namespace(role, "ip", "addr", "add", address + "/24", "dev", iface)
            namespace(role, "ip", "link", "set", iface, "up")
        namespace(role, "sysctl", "-qw", "net.ipv4.ip_forward=1")
        rules = f"""
table inet dk_filter {{
    chain transit {{
        type filter hook forward priority filter; policy drop;
        ct state established,related accept
        iifname "inside" oifname "outside" ip daddr {BASTION_IP} tcp dport 22 \
            ct state new counter accept comment "allowed-ssh"
        iifname "outside" oifname "inside" ct state new counter drop comment "blocked-ingress"
    }}
}}
table ip dk_nat {{
    chain outbound {{
        type nat hook postrouting priority srcnat; policy accept;
        oifname "outside" ip saddr {inside.rsplit('.', 1)[0]}.0/24 counter masquerade comment "source-nat"
    }}
}}
"""
        config = Path(f"/root/{name}.nft")
        config.write_text(rules)
        namespace(role, "nft", "-f", str(config))
        # A real route for the inbound negative; the router, rather than a
        # missing route in the public host, must reject the new connection.
        ip("route", "add", f"{inside.rsplit('.', 1)[0]}.0/24", "via", public, "dev", "dk-public")
    return {"offline_packages": hashes, "independent_router_namespaces": True}


def plan(role):
    return cli("setup", "--plan", "--topology", str(FIXTURE / "topology.toml"), "--host", role)["data"]


def install_accounts(case, role):
    logins = []
    for uid, (name, _, target, login) in enumerate(accesses(case), 10002):
        if target != role:
            continue
        logins.append(login)
        user(login, uid, "/bin/sh" if role == "compute" else "/usr/sbin/nologin")
        home = Path("/home") / login
        ssh = home / ".ssh"
        ssh.mkdir()
        own(ssh, 0o700, uid)
        write(ssh / "authorized_keys", Path("/root", name + ".pub").read_bytes(), 0o600, uid)
        if role == "compute":
            write(home / "dutkit", (FIXTURE / "dutkit").read_bytes(), 0o700, uid)
            write(home / "alice.token", (FIXTURE / "alice.token").read_bytes(), 0o600, uid)
    allow_user(" ".join(logins))


def start_bastion(case):
    router = configure_routers(case)
    install_accounts(case, "bastion")
    reviewed = plan("bastion")
    paths = [file["path"] for file in reviewed["files"]]
    assert sorted(paths) == sorted(f"sshd/dutkit-{case}-{name}.conf"
                                   for name, _, target, _ in accesses(case) if target == "bastion")
    hashes = {}
    for name in paths:
        destination = Path("/etc/ssh/sshd_config.d") / Path(name).name
        assert not destination.exists()
        content = generated_file(reviewed, name)
        write(destination, content, 0o644)
        assert destination.read_bytes() == content
        hashes[name] = sha(destination)
    ssh_ready()
    if case == "coloc03":
        runtime, = reviewed["steps"]
        assert runtime["kind"] == "gateway_runtime" and runtime["bind"] == "127.0.0.1"
        # This guest uses only numeric addresses. Drop the stock resolver's
        # wildcard LLMNR listener so the fixture exposes only SSH.
        call(["systemctl", "stop", "systemd-resolved.service"])
        start_mock_gateway()
        call(["/fixture/dutkitd", "credentials", "issue", "--store", "/fixture/credentials.json",
              "--credential-id", "observer-key", "--principal", "observer", "--role", "observer",
              "--token-file", "/fixture/observer.token"], user=True)
    return {**router, "generated_policy_sha256": hashes}


def start_unit(case, role):
    name = f"dutkit-{case}-{role}-bastion.service"
    unit = Path("/etc/systemd/system") / name
    data = generated_file(plan(role), "systemd/" + name)
    assert not unit.exists()
    write(unit, data, 0o644)
    assert unit.read_bytes() == data
    call(["systemctl", "daemon-reload"])
    call(["systemctl", "start", name])
    assert call(["systemctl", "is-enabled", name], expected=None).stdout == b"disabled\n"
    return sha(unit)


def start_mock_gateway():
    provision_mock_gateway()
    write(Path("/etc/systemd/system") / UNIT, manual_gateway_unit().encode(), 0o644)
    call(["systemctl", "daemon-reload"])
    call(["systemctl", "start", UNIT])
    ready()
    listener(18765)


def start_gateway(case):
    start_mock_gateway()
    return {"unit_sha256": start_unit(case, "gateway")}


def start_compute(case):
    if case == "coloc01":
        start_mock_gateway()
    own(FIXTURE / "alice.token", 0o600)
    if WORKSTATION[case] != "compute":
        install_accounts(case, "compute")
        ssh_ready()
    hash_value = start_unit(case, "compute")
    if case == "coloc01":
        return {"unit_sha256": hash_value, **verify_local_gateway()}
    wait_forwarded({})
    listener(28765)
    assert forwarded_cli("status")["backend"] == "mock"
    assert forwarded_cli("connect")["mcp_compatible"]
    report = {"unit_sha256": hash_value, "compute_status": "mock", "compute_mcp": True}
    if case == "coloc03":
        no_listener(18765)
        assert call(["pgrep", "-x", "dutkitd"], expected=1).stdout == b""
        args, = [step["arguments"] for step in plan("compute")["steps"] if step["kind"] == "ssh"]
        assert args.count("-L") == 1 and args[args.index("-L") + 1] == "127.0.0.1:28765:127.0.0.1:18765"
        own(FIXTURE / "observer.token", 0o600)
        observer = {"port": 28765, "token_file": "/fixture/observer.token"}
        assert len(cli("devices", "list", **observer)["data"]) == 1
        denied = cli("lease", "acquire", "bench-uart-01", expected=3, **observer)["error"]["code"]
        assert denied == "FORBIDDEN"
        report.update(mcp_auth_status=mcp_auth_status(28765), observer_acquire=denied, gateway_processes=0)
    return report


def listener(port):
    lines = call(["ss", "-H", "-ltn", "sport", "=", f":{port}"]).stdout.decode().splitlines()
    assert len(lines) == 1 and lines[0].split()[3] == f"127.0.0.1:{port}"


def no_listener(port):
    assert call(["ss", "-H", "-ltn", "sport", "=", f":{port}"]).stdout == b""


def verify_local_gateway():
    reviewed = plan("compute")
    assert set(reviewed["roles"]) == {"compute", "gateway"}
    endpoint, = [step for step in reviewed["steps"] if step["kind"] == "agent_endpoint"]
    assert endpoint["bind"] == "127.0.0.1" and endpoint["port"] == 18765
    ssh, = [step for step in reviewed["steps"] if step["kind"] == "ssh"]
    args = ssh["arguments"]
    assert not ssh["interactive"] and "-L" not in args and args.count("-R") == 1
    assert args[args.index("-R") + 1] == f"127.0.0.1:{REVERSE_SSH}:127.0.0.1:22"
    assert [file["path"] for file in reviewed["files"]] == ["systemd/dutkit-coloc01-compute-bastion.service"]
    no_listener(28765)
    assert forwarded_cli("status", port=18765)["backend"] == "mock"
    mcp = forwarded_cli("connect", port=18765)
    assert mcp["mcp_compatible"] and mcp["tool_count"] > 0
    return {"local_endpoint": "127.0.0.1:18765", "local_mcp_tool_count": mcp["tool_count"]}


def stop_engineer_tunnel():
    unit = "dutkit-coloc01-compute-bastion.service"
    call(["systemctl", "stop", unit])
    assert call(["systemctl", "is-active", unit], expected=3).stdout == b"inactive\n"
    return verify_local_gateway()


def verify_bastion_stopped():
    no_listener(REVERSE_SSH)
    no_listener(REVERSE_MCP)
    return {"reverse_listeners_after_stop": []}


def gateway_tunnel(action):
    unit = NAT03_GATEWAY_UNIT
    pid = call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.strip()
    assert int(pid) > 0
    call(["systemctl", action, unit])
    state = "inactive" if action == "stop" else "active"
    status = call(["systemctl", "is-active", unit], expected=3 if action == "stop" else 0)
    assert status.stdout.decode().strip() == state
    assert cli("health")["data"]["backend"] == "mock"
    assert call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.strip() == pid
    return {"unit_state": state, "mock_daemon_pid": int(pid)}


def verify_gateway_listener(present):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        rows = call(["ss", "-H", "-ltn", "sport", "=", f":{REVERSE_MCP}"]).stdout.decode().splitlines()
        if [row.split()[3] for row in rows] == ([f"127.0.0.1:{REVERSE_MCP}"] if present else []):
            listener(REVERSE_SSH)
            return {"mcp_reverse_listener": present, "ssh_reverse_listener": True}
        time.sleep(0.1)
    raise RuntimeError("bastion MCP reverse listener did not reach expected state")


def wait_unit_journal(unit, *messages):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        journal = call(["journalctl", "--unit", unit, "-n", "40", "--no-pager", "-o", "cat"]).stdout
        if all(message in journal for message in messages):
            return
        time.sleep(0.1)
    raise RuntimeError("generated unit did not log the expected SSH failure")


def bastion_host_key_mismatch():
    unit = NAT03_COMPUTE_UNIT
    unit_path = Path("/etc/systemd/system", unit)
    pin_path = Path("/home/dutkit/.ssh/known_hosts")
    original_pin = pin_path.read_bytes()
    host, key_type, key_body, *_ = original_pin.split()
    alternate_type, alternate_body, *_ = Path("/root/mismatched-bastion.pub").read_bytes().split()
    assert len(original_pin.splitlines()) == 1 and host == BASTION_IP.encode()
    assert key_type == alternate_type == b"ssh-ed25519" and key_body != alternate_body
    wrong_pin = b" ".join((host, alternate_type, alternate_body)) + b"\n"
    unit_digest = sha(unit_path)
    before = forwarded_cli("connect")
    assert before["mcp_compatible"] and before["tool_count"] > 0
    call(["systemctl", "stop", unit])
    try:
        write(pin_path, wrong_pin, 0o600, 10001)
        call(["systemctl", "start", unit])
        wait_unit_journal(unit, b"REMOTE HOST IDENTIFICATION HAS CHANGED!", b"Host key verification failed")
        no_listener(28765)
        forwarded_cli("connect", expected=5)
        assert pin_path.read_bytes() == wrong_pin
    finally:
        # Stop any scheduled systemd restart before putting the correct pin back.
        call(["systemctl", "stop", unit])
        write(pin_path, original_pin, 0o600, 10001)
    call(["systemctl", "start", unit])
    wait_forwarded({})
    listener(28765)
    after = forwarded_cli("connect")
    assert after["mcp_compatible"] and after["tool_count"] == before["tool_count"]
    assert sha(unit_path) == unit_digest and pin_path.read_bytes() == original_pin
    return {"verified": True, "ssh_rejection": "host-key-mismatch", "local_forward_during_mismatch": False,
            "connect_exit_during_mismatch": 5, "automatic_pin_replacement": False,
            "original_pin_restored": True, "generated_unit_unchanged": True,
            "mcp_tool_count_before": before["tool_count"], "mcp_tool_count_after": after["tool_count"]}


def wrong_client_key():
    unit = NAT03_COMPUTE_UNIT
    unit_path = Path("/etc/systemd/system", unit)
    key_path = Path("/home/dutkit/.ssh/compute-bastion")
    pin_path = key_path.with_name("known_hosts")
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
            no_listener(28765)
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
    listener(28765)
    after = forwarded_cli("connect")
    assert after["mcp_compatible"] and after["tool_count"] == before["tool_count"]
    assert sha(unit_path) == unit_digest and sha(pin_path) == pin_digest
    return {"verified": True, "ssh_rejection": "publickey-authentication", "ssh_exit": 255,
            "local_forward_with_wrong_key": False, "connect_exit_with_wrong_key": 5,
            "original_identity_restored": True, "generated_unit_and_host_pin_unchanged": True,
            "mcp_tool_count_before": before["tool_count"], "mcp_tool_count_after": after["tool_count"]}


def check_conflict_listener(process):
    assert process.poll() is None
    with socket.create_connection(("127.0.0.1", 28765), timeout=2) as connection:
        with connection.makefile("rb") as stream:
            assert stream.readline(64) == b"dutkit-port-fixture\n"
    row, = call(["ss", "-H", "-ltnp", "sport", "=", ":28765"]).stdout.splitlines()
    assert row.split()[3] == b"127.0.0.1:28765" and f"pid={process.pid},".encode() in row


def local_port_conflict():
    unit = NAT03_COMPUTE_UNIT
    unit_path = Path("/etc/systemd/system", unit)
    unit_digest = sha(unit_path)
    before = forwarded_cli("connect")
    assert before["mcp_compatible"] and before["tool_count"] > 0
    call(["systemctl", "stop", unit])
    no_listener(28765)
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
    no_listener(28765)
    call(["systemctl", "start", unit])
    wait_forwarded({})
    listener(28765)
    after = forwarded_cli("connect")
    assert after["mcp_compatible"] and after["tool_count"] == before["tool_count"]
    assert sha(unit_path) == unit_digest
    return {"verified": True, "ssh_failure": "address-in-use", "ssh_exit": 255,
            "foreign_listener_preserved": True, "generated_unit_unchanged": True,
            "mcp_tool_count_before": before["tool_count"], "mcp_tool_count_after": after["tool_count"]}


def counters(role):
    ruleset = json.loads(namespace(role, "nft", "-j", "list", "ruleset").stdout)
    return {rule["comment"]: next(expression["counter"]["packets"] for expression in rule["expr"]
                                  if "counter" in expression)
            for entry in ruleset["nftables"] if (rule := entry.get("rule")) and "comment" in rule}


def verify_bastion(case):
    ports = []
    if case in GATEWAY:
        no_listener(REVERSE_MCP)
    else:
        ports.append(REVERSE_MCP)
    if WORKSTATION[case] == "compute":
        no_listener(REVERSE_SSH)
    else:
        ports.append(REVERSE_SSH)
    for port in ports:
        listener(port)
    established = call(["ss", "-H", "-tn", "state", "established", "sport", "=", ":22"]).stdout.splitlines()
    report = {}
    for role, (address, _, public, _, _) in private_links(case).items():
        # Workstation uses an on-demand jump, unlike the persistent units.
        if role != "workstation":
            assert any(public.encode() + b":" in line for line in established)
        before = counters(role)
        assert before["source-nat"] and before["allowed-ssh"]
        try:
            with socket.create_connection((address, 22), timeout=1):
                raise AssertionError("unsolicited inbound SSH unexpectedly connected")
        except TimeoutError:
            pass
        after = counters(role)
        assert after["blocked-ingress"] > before["blocked-ingress"]
        address_field = "masquerade_address" if role == "workstation" else "translated_peer"
        report[role] = {address_field: public, "counters": after, "direct_ingress_denied": True}
    evidence = {"loopback_reverse_listeners": ports, "nat": report}
    if case == "coloc03":
        listener(18765)
        pid = call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.strip()
        assert call(["pgrep", "-x", "dutkitd"]).stdout.splitlines() == [pid]
        sockets = call(["ss", "-H", "-ltn"]).stdout.decode().splitlines()
        public_ports = {int(port) for line in sockets
                        for address, port in [line.split()[3].rsplit(":", 1)]
                        if address in (BASTION_IP, "*", "0.0.0.0", "[::]")}
        assert public_ports == {22}
        evidence.update(public_tcp_ports=sorted(public_ports), gateway_processes=1, gateway_endpoint="127.0.0.1:18765")
    return evidence


def exec_denial(arguments, machine_option):
    prefix = arguments[:arguments.index(machine_option)]
    result = call(["ssh", *prefix, arguments[-1], "true"], expected=255, user=True)
    validate_machine_exec_denial(result)
    return result.returncode


def engineer_command(case):
    workstation = WORKSTATION[case]
    reviewed = plan(workstation)
    steps = [s for s in reviewed["steps"] if s["kind"] == "ssh"]
    if workstation == "workstation":
        assert reviewed["roles"] == ["workstation"] and not reviewed["files"] and len(steps) == 1
        assert call(["hostname"]).stdout == b"dutkit-workstation\n"
    if case == "coloc03":
        assert call(["pgrep", "-x", "dutkitd"], expected=1).stdout == b""
    interactive, = [s for s in steps if s["interactive"]]
    jump = interactive["jump"]["arguments"]
    assert interactive["jump"]["target"] == "bastion" and jump[-3:-1] == ["-W", f"127.0.0.1:{REVERSE_SSH}"]
    args = interactive["arguments"]
    assert args[-1] == "fixture_engineer@127.0.0.1" and args[args.index("-p") + 1] == str(REVERSE_SSH)
    assert f"HostKeyAlias={LINKS['compute'][0]}" in args
    assert all("%" not in arg for arg in jump)
    proxy = "ProxyCommand=" + shlex.join(["/usr/bin/ssh", *jump])
    return ["ssh", "-o", proxy, *args], jump


def engineer(case, request_pty=False):
    command, jump = engineer_command(case)
    workstation = WORKSTATION[case]
    port = 18765 if case == "coloc01" else 28765
    client = f"~/dutkit --endpoint http://127.0.0.1:{port} --token-file ~/alice.token --output json"
    remote = f"set -e; hostname; id -u; {client} connect; {client} devices list"
    pty_evidence = {}
    if request_pty:
        command.insert(1, "-tt")
        remote = "set -e; test -t 0; test -t 1; test -t 2; tty; " + remote
    output = call([*command, remote], user=True).stdout.decode().splitlines()
    if request_pty:
        terminal = output.pop(0)
        assert re.fullmatch(r"/dev/pts/\d+", terminal)
        pty_evidence = {"engineer_pty_allocated": True, "engineer_pty_device_class": "devpts"}
    host, uid, connected, inventory = output
    assert host == "dutkit-compute" and uid == ("10004" if case in GATEWAY else "10005")
    mcp, devices = json.loads(connected), json.loads(inventory)
    assert mcp["ok"] and mcp["data"]["mcp_compatible"] and mcp["data"]["tool_count"] > 0
    assert devices["ok"] and len(devices["data"]) == 1
    return {"generated_jump": True, "compute_engineer_uid": int(uid), "source_host": workstation, **pty_evidence,
            "mcp_tool_count": mcp["data"]["tool_count"], "inventory_count": len(devices["data"]),
            "jump_machine_exec_exit": exec_denial(jump, "-W")}


def engineer_continuity():
    command, _ = engineer_command("nat03")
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
    args = ["runuser", "-u", "dutkit", "--", *command, remote]
    os.execvpe(args[0], args, ENV)


TMUX = ["tmux", "-L", "dutkit-nat03", "-f", "/dev/null"]
TMUX_SESSION = "dutkit-engineer"
TMUX_MARKER = "set-before-jump-disconnect"


def engineer_tmux(action):
    command, _ = engineer_command("nat03")
    remote = shlex.join([*TMUX, action, "-s" if action == "new-session" else "-t", TMUX_SESSION])
    args = ["runuser", "-u", "dutkit", "--", command[0], "-tt", *command[1:], remote]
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


def drop_bastion_connection(role):
    return drop_ssh_connection("dst", LINKS[role][2])


def drop_workstation_jump():
    drop_bastion_connection("workstation")
    listener(REVERSE_SSH)
    listener(REVERSE_MCP)
    return {"closed_workstation_connections": 1, "reverse_listeners_preserved": True}


def compute_mcp_during_jump_outage():
    detached = tmux_state(attached=False)
    connected = forwarded_cli("connect")
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    return {**detached, "mcp_tool_count": connected["tool_count"]}


def machine_denial(role):
    step, = [s for s in plan(role)["steps"] if s["kind"] == "ssh" and not s["interactive"]]
    return {f"{role}_machine_exec_exit": exec_denial(step["arguments"], "-N")}


def forwarding_account(role):
    if role == "workstation":
        _, arguments = engineer_command("nat03")
        prefix = arguments[:arguments.index("-W")]
    else:
        step, = [s for s in plan(role)["steps"] if s["kind"] == "ssh" and not s["interactive"]]
        arguments = step["arguments"]
        prefix = arguments[:arguments.index("-N")]
    return prefix, arguments[-1]


def forwarding_policy_denial(role):
    prefix, target = forwarding_account(role)
    sftp = call(["ssh", *prefix, "-s", target, "sftp"], expected=255, user=True)
    validate_machine_exec_denial(sftp)
    direct = call(["ssh", *prefix, "-W", "127.0.0.1:22", target], expected=255, user=True)
    assert direct.stdout == b"" and b"administratively prohibited" in direct.stderr
    reverse = call(["ssh", *prefix, "-N", "-T", "-o", "ExitOnForwardFailure=yes",
                    "-R", f"127.0.0.1:{UNAPPROVED_REVERSE}:127.0.0.1:22", target], expected=255, user=True)
    assert reverse.stdout == b"" and b"remote port forwarding failed" in reverse.stderr
    return {"sftp_exit": sftp.returncode, "unapproved_direct_exit": direct.returncode,
            "unapproved_reverse_exit": reverse.returncode}


def forwarding_pty_denial(role):
    prefix, target = forwarding_account(role)
    result = call(["ssh", *prefix, "-tt", target, "tty"], expected=255, user=True)
    validate_machine_exec_denial(result)
    return {"forced_pty_exit": result.returncode, "session_channel_rejected": True}


def bastion_session_policy(directive, field):
    settings = {}
    for _, source, target, login in accesses("nat03"):
        if target != "bastion":
            continue
        public = LINKS[source][2]
        context = f"user={login},addr={public},host={public},laddr={BASTION_IP},lport=22"
        output = call(["/usr/sbin/sshd", "-T", "-C", context]).stdout.splitlines()
        assert directive in output and b"maxsessions 0" in output
        settings[source] = {field: False, "max_sessions": 0}
    assert set(settings) == {"gateway", "compute", "workstation"}
    return settings


def forwarding_agent_denial(role):
    prefix, target = forwarding_account(role)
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


def forwarding_x11_denial(role):
    prefix, target = forwarding_account(role)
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


def forwarding_tun_denial(role):
    prefix, target = forwarding_account(role)
    interface = f"tun{TUN_TEST_UNIT}"
    ip("tuntap", "add", "dev", interface, "mode", "tun", "user", "10001")
    try:
        result = call(["ssh", "-v", *prefix, "-N", "-T", "-o", "ExitOnForwardFailure=yes",
                       "-w", f"{TUN_TEST_UNIT}:{TUN_TEST_UNIT}", target], expected=255, user=True)
        assert result.stdout == b"" and f"Tunnel forwarding using interface {interface}".encode() in result.stderr
        assert b"Remote: Server has rejected tunnel device forwarding" in result.stderr
        assert b"Tunnel forwarding failed" in result.stderr
    finally:
        ip("tuntap", "del", "dev", interface, "mode", "tun")
    return {"local_tun_opened": True, "server_rejected_tun": True, "ssh_exit": result.returncode}


def verify_no_bastion_tun():
    interfaces = json.loads(ip("-j", "link", "show").stdout)
    assert f"tun{TUN_TEST_UNIT}" not in {interface["ifname"] for interface in interfaces}
    return {"bastion_test_tun_absent": True}


def verify_policy_listeners():
    no_listener(UNAPPROVED_REVERSE)
    listener(REVERSE_MCP)
    listener(REVERSE_SSH)
    return {"unapproved_reverse_listener_absent": True, "authorized_reverse_listeners": [REVERSE_MCP, REVERSE_SSH]}


def set_ssh_key_authorized(role, authorized):
    login = "fixture_engineer" if role == "engineer" else f"{role}_forward"
    access = "engineer-compute" if role == "engineer" else f"{role}-bastion"
    keys = Path(f"/home/{login}/.ssh/authorized_keys")
    backup = Path(f"/root/{role}-authorized-keys-revoked")
    source, destination = (backup, keys) if authorized else (keys, backup)
    original = Path(f"/root/{access}.pub").read_bytes()
    assert not destination.exists() and source.read_bytes() == original
    os.replace(source, destination)
    assert not source.exists() and destination.read_bytes() == original
    return {"original_authorized_key_restored" if authorized else "authorized_key_removed": True}


def probe_revoked_machine_key(role):
    step, = [s for s in plan(role)["steps"] if s["kind"] == "ssh"]
    args = step["arguments"]
    fresh = call(["ssh", *args[:args.index("-N")], args[-1], "true"], expected=255, user=True)
    assert fresh.stdout == b"" and b"Permission denied (publickey)" in fresh.stderr
    return {"new_ssh_exit": fresh.returncode}


def probe_revoked_compute_key():
    denied = probe_revoked_machine_key("compute")
    result = forwarded_cli("connect")
    assert result["mcp_compatible"] and result["tool_count"] > 0
    return {**denied, "existing_mcp_tool_count": result["tool_count"]}


def probe_revoked_engineer_login(jump_revoked):
    command, jump = engineer_command("nat03")
    fresh = call([*command, "true"], expected=255, user=True)
    rejected_target = jump[-1] if jump_revoked else command[-1]
    reason = f"{rejected_target}: Permission denied (publickey)".encode()
    assert fresh.stdout == b"" and reason in fresh.stderr
    field = "jump_publickey_denied" if jump_revoked else "compute_publickey_denied"
    return {"new_ssh_exit": fresh.returncode, field: True}


def compute_mcp_probe():
    result = forwarded_cli("connect")
    assert result["mcp_compatible"] and result["tool_count"] > 0
    return {"mcp_tool_count": result["tool_count"]}


def issue_second_tester():
    call(["/fixture/dutkitd", "credentials", "issue", "--store", "/fixture/credentials.json",
          "--credential-id", "bob-key", "--principal", "bob", "--role", "tester",
          "--token-file", "/fixture/bob.token"], user=True)
    return {"second_tester_issued": True}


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
                                            "clientInfo": {"name": "dutkit-nat03-lease", "version": "1"}})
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
    listener(28765)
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


def running_unit_pid(unit):
    pid = int(call(["systemctl", "show", "-p", "MainPID", "--value", unit]).stdout.strip())
    assert pid > 0
    return pid


def mcp_acquire_before_restart():
    assert not LEASE_RESTART_STATE.exists()
    ttl = 120
    device = "bench-uart-01"
    token = (FIXTURE / "alice.token").read_text().strip()
    compute_pid = running_unit_pid(NAT03_COMPUTE_UNIT)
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
    gateway_ssh_pid = running_unit_pid(NAT03_GATEWAY_UNIT)
    call(["systemctl", "restart", UNIT])
    ready()
    assert running_unit_pid(UNIT) != daemon_pid
    assert running_unit_pid(NAT03_GATEWAY_UNIT) == gateway_ssh_pid
    current = database.stat()
    assert (original.st_dev, original.st_ino) == (current.st_dev, current.st_ino)
    return {"mock_daemon_pid_changed": True, "same_runtime_database_inode": True, "gateway_ssh_pid_unchanged": True}


def mcp_verify_after_restart():
    state = json.loads(LEASE_RESTART_STATE.read_bytes())
    original = state["lease"]
    token = (FIXTURE / "alice.token").read_text().strip()
    assert running_unit_pid(NAT03_COMPUTE_UNIT) == state["compute_pid"]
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


def check_revoked_gateway_reconnect():
    wait_unit_journal(NAT03_GATEWAY_UNIT, b"Permission denied (publickey)", b"status=255/")
    assert cli("health")["data"]["backend"] == "mock"
    pid = int(call(["systemctl", "show", "-p", "MainPID", "--value", UNIT]).stdout.strip())
    assert pid > 0
    return {"reconnect_denied": True, "mock_daemon_pid": pid}


def check_revoked_reconnect():
    wait_unit_journal(NAT03_COMPUTE_UNIT, b"Permission denied (publickey)", b"status=255/")
    no_listener(28765)
    forwarded_cli("connect", expected=5)
    return {"reconnect_denied": True, "connect_exit": 5}


def recover_compute_key():
    call(["systemctl", "restart", NAT03_COMPUTE_UNIT])
    wait_forwarded({})
    listener(28765)
    result = forwarded_cli("connect")
    assert result["mcp_compatible"] and result["tool_count"] > 0
    return {"mcp_tool_count": result["tool_count"], "unit_sha256": sha(Path("/etc/systemd/system", NAT03_COMPUTE_UNIT))}


def check_listeners_after_compute_drop():
    no_listener(REVERSE_SSH)
    listener(REVERSE_MCP)
    return {"compute_reverse_ssh_absent": True, "gateway_mcp_reverse_preserved": True}


def local_workstation():
    reviewed = plan("compute")
    assert set(reviewed["roles"]) == {"compute", "workstation"}
    step, = [s for s in reviewed["steps"] if s["kind"] == "ssh"]
    args = step["arguments"]
    assert not step["interactive"] and step["jump"] is None
    assert args.count("-L") == 1 and "-R" not in args
    assert args[args.index("-L") + 1] == f"127.0.0.1:28765:127.0.0.1:{REVERSE_MCP}"
    assert call(["hostname"]).stdout == b"dutkit-compute\n"
    assert call(["id", "-u"], user=True).stdout == b"10001\n"
    connected = forwarded_cli("connect")
    inventory = call(["/fixture/dutkit", "--endpoint", "http://127.0.0.1:28765",
                      "--token-file", "/fixture/alice.token", "--timeout", "2",
                      "--output", "json", "devices", "list"], user=True)
    devices = json.loads(inventory.stdout)
    assert connected["mcp_compatible"] and connected["tool_count"] > 0
    assert devices["ok"] and len(devices["data"]) == 1
    return {"local_workstation": True, "mcp_tool_count": connected["tool_count"],
            "inventory_count": len(devices["data"]), "generated_compute_reverse_ssh": False}


def main():
    os.umask(0o077)
    nonce, phase, case = sys.argv[1:]
    require_guest(nonce)
    assert case in WORKSTATION
    assert Path("/etc/debian_version").read_text().split(".")[0] == "13"
    assert Path("/proc/1/comm").read_text().strip() == "systemd"
    if case == "nat03":
        if phase == "engineer-continuity":
            engineer_continuity()
        if phase in ("tmux-new", "tmux-attach"):
            engineer_tmux("new-session" if phase == "tmux-new" else "attach-session")
        if phase == "tmux-install":
            report = {}
            install_fixture_packages(report, nonce)
            print(json.dumps({**report["fixture_packages"], "version": call(["tmux", "-V"]).stdout.decode().strip()}))
            return
        phases = {"gateway-tunnel-stop": lambda: gateway_tunnel("stop"),
                  "gateway-tunnel-start": lambda: gateway_tunnel("start"),
                  "bastion-mcp-off": lambda: verify_gateway_listener(False),
                  "bastion-mcp-on": lambda: verify_gateway_listener(True),
                  "bastion-host-key-mismatch": bastion_host_key_mismatch,
                  "local-port-conflict": local_port_conflict,
                  "wrong-client-key": wrong_client_key,
                  "forwarding-policy-listeners": verify_policy_listeners,
                  "forwarding-policy-gateway": lambda: forwarding_policy_denial("gateway"),
                  "forwarding-policy-compute": lambda: forwarding_policy_denial("compute"),
                  "forwarding-policy-workstation": lambda: forwarding_policy_denial("workstation"),
                  "bastion-pty-policy": lambda: bastion_session_policy(b"permittty no", "permit_tty"),
                  "pty-gateway": lambda: forwarding_pty_denial("gateway"),
                  "pty-compute": lambda: forwarding_pty_denial("compute"),
                  "pty-workstation": lambda: forwarding_pty_denial("workstation"),
                  "engineer-pty": lambda: engineer(case, request_pty=True),
                  "bastion-agent-policy": lambda: bastion_session_policy(b"allowagentforwarding no",
                                                                         "allow_agent_forwarding"),
                  "agent-gateway": lambda: forwarding_agent_denial("gateway"),
                  "agent-compute": lambda: forwarding_agent_denial("compute"),
                  "agent-workstation": lambda: forwarding_agent_denial("workstation"),
                  "bastion-x11-policy": lambda: bastion_session_policy(b"x11forwarding no", "x11_forwarding"),
                  "x11-gateway": lambda: forwarding_x11_denial("gateway"),
                  "x11-compute": lambda: forwarding_x11_denial("compute"),
                  "x11-workstation": lambda: forwarding_x11_denial("workstation"),
                  "bastion-tun-policy": lambda: bastion_session_policy(b"permittunnel no", "permit_tunnel"),
                  "tun-gateway": lambda: forwarding_tun_denial("gateway"),
                  "tun-compute": lambda: forwarding_tun_denial("compute"),
                  "tun-workstation": lambda: forwarding_tun_denial("workstation"),
                  "bastion-no-test-tun": verify_no_bastion_tun,
                  "revoke-compute-key": lambda: set_ssh_key_authorized("compute", False),
                  "probe-revoked-compute-key": probe_revoked_compute_key,
                  "drop-compute-ssh": lambda: drop_bastion_connection("compute"),
                  "check-revoked-compute-reconnect": check_revoked_reconnect,
                  "check-listeners-after-compute-drop": check_listeners_after_compute_drop,
                  "restore-compute-key": lambda: set_ssh_key_authorized("compute", True),
                  "recover-compute-key": recover_compute_key,
                  "revoke-gateway-key": lambda: set_ssh_key_authorized("gateway", False),
                  "probe-revoked-gateway-key": lambda: probe_revoked_machine_key("gateway"),
                  "drop-gateway-ssh": lambda: drop_bastion_connection("gateway"),
                  "check-revoked-gateway-reconnect": check_revoked_gateway_reconnect,
                  "restore-gateway-key": lambda: set_ssh_key_authorized("gateway", True),
                  "gateway-tunnel-restart": lambda: gateway_tunnel("restart"),
                  "revoke-workstation-key": lambda: set_ssh_key_authorized("workstation", False),
                  "probe-revoked-workstation-key": lambda: probe_revoked_engineer_login(jump_revoked=True),
                  "restore-workstation-key": lambda: set_ssh_key_authorized("workstation", True),
                  "revoke-engineer-key": lambda: set_ssh_key_authorized("engineer", False),
                  "probe-revoked-engineer-key": lambda: probe_revoked_engineer_login(jump_revoked=False),
                  "drop-engineer-ssh": lambda: drop_ssh_connection("src", "127.0.0.1", "dst", "127.0.0.1"),
                  "restore-engineer-key": lambda: set_ssh_key_authorized("engineer", True),
                  "compute-mcp-probe": compute_mcp_probe,
                  "issue-second-tester": issue_second_tester,
                  "mcp-lease-ttl": mcp_lease_ttl,
                  "mcp-acquire-before-restart": mcp_acquire_before_restart,
                  "mock-daemon-restart": restart_mock_daemon,
                  "mcp-verify-after-restart": mcp_verify_after_restart,
                  "tunnel-auth": tunnel_auth,
                  "tmux-initial": lambda: tmux_state(attached=True, seed=True),
                  "drop-workstation-jump": drop_workstation_jump,
                  "compute-mcp-during-jump-outage": compute_mcp_during_jump_outage,
                  "tmux-reattached": lambda: tmux_state(attached=True),
                  "tmux-detach": lambda: {"detached": tmux_on_compute("detach-client", "-s", TMUX_SESSION).returncode == 0}}
        if phase in phases:
            print(json.dumps(phases[phase]()))
            return
    if phase == "bastion" or phase in private_links(case):
        result = prepare(case, phase)
    else:
        result = {"bastion-start": lambda: start_bastion(case), "gateway-start": lambda: start_gateway(case),
                  "compute-start": lambda: start_compute(case), "bastion-verify": lambda: verify_bastion(case),
                  "engineer": lambda: engineer(case), "compute-denial": lambda: machine_denial("compute"),
                  "gateway-denial": lambda: machine_denial("gateway"),
                  "stop-engineer-tunnel": stop_engineer_tunnel, "bastion-stopped": verify_bastion_stopped,
                  "local-workstation": local_workstation}[phase]()
    print(json.dumps(result))


if __name__ == "__main__":
    main()
