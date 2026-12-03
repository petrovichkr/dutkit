"""Three Debian guests on a private QEMU Ethernet LAN."""
from contextlib import contextmanager, nullcontext
import hashlib
import json
import os
from pathlib import Path
import select
import re
import shlex
import subprocess
import time

import harness as h
from lan_guest import LAN


HOSTS = {
    "gateway": 2222,
    "compute": 2223,
    "workstation": 2224,
}
LAN_PORTS = {"compute": 19020, "workstation": 19030}


def lan_network(role):
    # The gateway QEMU process is the Ethernet hub, including its own NIC.
    # Both external hub ports listen only on the networkless container loopback.
    if role == "gateway":
        args = ["-netdev", "hubport,id=lan,hubid=0"]
        for peer, port in LAN_PORTS.items():
            args.extend(["-netdev", f"socket,id=socket_{peer},listen=127.0.0.1:{port}",
                         "-netdev", f"hubport,id=hub_{peer},hubid=0,netdev=socket_{peer}"])
    else:
        args = ["-netdev", f"socket,id=lan,connect=127.0.0.1:{LAN_PORTS[role]}"]
    return args + ["-device", f"virtio-net-pci,netdev=lan,mac={LAN[role][1]}"]


class Guest:
    script = "lan_guest.py"

    def __init__(self, role, port, network):
        self.role = role
        self.port = port
        self.directory = Path("/fixture") / role
        self.directory.mkdir(mode=0o700)
        self.nonce = h.seed_guest(self.directory, self.port, f"dutkit-{role}")
        self.qemu = h.qemu_command(self.directory, self.port) + network
        self.ssh = h.ssh_command(self.directory, self.port)
        self.options = self.ssh[1:-1]
        self.options[self.options.index("-p")] = "-P"

    def to_guest(self, sources, destination):
        h.run(["scp", *self.options, *map(str, sources), f"root@127.0.0.1:{destination}"], timeout=60)

    def from_guest(self, source, destination):
        h.run(["scp", *self.options, f"root@127.0.0.1:{source}", str(destination)], timeout=30)
        destination.chmod(0o600)

    def provision_files(self):
        h.run(self.ssh + ["install -d -m 0700 /fixture"])
        scripts = ("/opt/vm/guest.py", "/opt/vm/lan_guest.py", f"/opt/vm/{self.script}")
        self.to_guest(("/fixture/dutkit", "/fixture/dutkitd", *dict.fromkeys(scripts), "/opt/vm/lab.toml"), "/fixture/")

    def command(self, phase, *arguments):
        remote = shlex.join(["python3", "-B", f"/fixture/{self.script}", self.nonce, phase, *arguments])
        return self.ssh + [remote]

    def phase(self, phase, report):
        report["phase"] = phase
        result = subprocess.run(self.command(phase), capture_output=True, timeout=100)
        if result.returncode:
            # Export only numeric locations, not arbitrary guest diagnostics.
            report["guest_failure_lines"] = [int(x) for x in re.findall(
                rb'File "/fixture/(?:nat_guest|lan_guest|guest)\.py", line (\d+)', result.stderr)]
            raise h.ToolFailure("ssh", result)
        return json.loads(result.stdout)


def install_package_inputs(compute):
    packages = h.fixture_package_files(Path("/opt/vm/packages"))
    index = [{"file": p.name, "size_bytes": p.stat().st_size,
              "sha256": hashlib.sha256(p.read_bytes()).hexdigest()} for p in packages]
    directory = "/root/dutkit-vm-packages"
    h.run(compute.ssh + [f"install -d -m 0700 {directory}"])
    compute.to_guest(packages, directory + "/")
    path = compute.directory / "index.json"
    path.write_text(json.dumps(index) + "\n")
    compute.to_guest((path,), directory + "/index.json")
    h.run(compute.ssh + ["chmod 0600 " + " ".join(
        [directory + "/index.json", *(f"{directory}/{p.name}" for p in packages)])])
    return {entry["file"]: entry["sha256"] for entry in index}


def wait_for_hub(process, ports):
    # A probe connection would take one of QEMU's two data connections.
    endpoints = {f"0100007F:{port:04X}" for port in ports}
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and process.poll() is None:
        with Path("/proc/net/tcp").open() as table:
            next(table)
            listeners = {fields[1] for line in table if (fields := line.split())[3] == "0A"}
        if endpoints <= listeners:
            return
        time.sleep(0.05)
    raise RuntimeError("private QEMU Ethernet hub did not open its loopback sockets")


def engineer_probe(session, expected, uid):
    session.stdin.write(b"probe\n")
    session.stdin.flush()
    deadline = time.monotonic() + 20
    response = bytearray()
    while not response.endswith(b"\n"):
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([session.stdout], [], [], remaining)[0]:
            raise RuntimeError("engineer probe timed out")
        chunk = os.read(session.stdout.fileno(), 4096)
        if not chunk or len(response) + len(chunk) > 16384:
            raise RuntimeError("engineer probe ended without a bounded response")
        response.extend(chunk)
    pid, host, user_id, code, payload = response.rstrip(b"\n").split(b"\t", 4)
    assert host == b"dutkit-compute" and int(user_id) == uid and int(pid) > 0
    assert int(code) == expected
    evidence = {"connect_exit": int(code)}
    if expected == 0:
        connected = json.loads(payload)
        assert connected["ok"] and connected["data"]["mcp_compatible"]
        evidence["mcp_tool_count"] = connected["data"]["tool_count"]
        assert evidence["mcp_tool_count"] > 0
    else:
        assert not payload
    return int(pid), evidence


def engineer_session(workstation):
    return subprocess.Popen(workstation.command("engineer-continuity"), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL)


def verify_transport_outage(workstation, compute, report):
    report["phase"] = "engineer-continuity-baseline"
    with engineer_session(workstation) as session:
        try:
            pid, before = engineer_probe(session, 0, 10003)
            stopped = compute.phase("compute-transport-stop", report)
            report["phase"] = "engineer-continuity-outage"
            outage_pid, during = engineer_probe(session, 5, 10003)
            restarted = compute.phase("compute-transport-start", report)
            report["phase"] = "engineer-continuity-recovery"
            recovered_pid, after = engineer_probe(session, 0, 10003)
            assert pid == outage_pid == recovered_pid and before["mcp_tool_count"] == after["mcp_tool_count"]
            session.stdin.close()
            assert session.wait(timeout=10) == 0
        finally:
            if session.poll() is None:
                session.kill()
    return {"verified": True, "same_engineer_session": True, "before": before,
            "during": {**stopped, **during}, "after": {**restarted, **after}}


def verify_compute_key_revocation(gateway, compute, report, expected_unit):
    removed = gateway.phase("revoke-compute-key", report)
    try:
        before = compute.phase("probe-revoked-compute-key", report)
        dropped = gateway.phase("drop-compute-ssh", report)
        denied = compute.phase("check-revoked-compute-reconnect", report)
    finally:
        previous_phase = report["phase"]
        restored = gateway.phase("restore-compute-key", report)
        report["phase"] = previous_phase
    recovered = compute.phase("recover-compute-key", report)
    assert recovered["unit_sha256"] == expected_unit
    assert recovered["mcp_tool_count"] == before["mcp_tool_count"]
    return {"verified": True, **removed, **restored, "before_disconnect": before,
            "after_disconnect": {**dropped, **denied},
            "after_restore": {"mcp_tool_count": recovered["mcp_tool_count"], "generated_unit_unchanged": True}}


@contextmanager
def revoked_engineer_key(compute, report, evidence):
    evidence.update(compute.phase("revoke-engineer-key", report))
    try:
        yield
    finally:
        previous_phase = report["phase"]
        evidence.update(compute.phase("restore-engineer-key", report))
        report["phase"] = previous_phase


def verify_engineer_tmux(workstation, compute, disconnect_host, disconnect_phase, report, *, revoke_key=False):
    def attach(phase):
        return subprocess.Popen(workstation.command(phase), stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL)

    revocation = {}
    key_scope = revoked_engineer_key(compute, report, revocation) if revoke_key else nullcontext()
    with attach("tmux-new") as session:
        try:
            before = compute.phase("tmux-initial", report)
            with key_scope:
                if revoke_key:
                    denied = workstation.phase("probe-revoked-engineer-key", report)
                    assert compute.phase("tmux-still-attached", report) == before and session.poll() is None
                    revocation["before_disconnect"] = {**denied, "same_tmux_client_and_pane": True}
                dropped = disconnect_host.phase(disconnect_phase, report)
                report["phase"] = "wait-for-engineer-disconnect"
                disconnected_exit = session.wait(timeout=15)
                assert disconnected_exit == 255
                during = compute.phase("compute-mcp-during-engineer-outage", report)
                assert during["pane_pid"] == before["pane_pid"]
                if revoke_key:
                    revocation["after_disconnect"] = workstation.phase("probe-revoked-engineer-key", report)
        finally:
            if session.poll() is None:
                session.kill()
    with attach("tmux-attach") as session:
        try:
            after = compute.phase("tmux-reattached", report)
            assert after["pane_pid"] == before["pane_pid"] and after["client_pid"] != before["client_pid"]
            compute.phase("tmux-detach", report)
            report["phase"] = "wait-for-reattached-engineer"
            assert session.wait(timeout=15) == 0
        finally:
            if session.poll() is None:
                session.kill()
    return {"verified": True, **dropped, "disconnected_ssh_exit": disconnected_exit,
            "mcp_tool_count_during_outage": during["mcp_tool_count"], "tmux_pane_pid_unchanged": True,
            "tmux_marker_preserved": after["marker_preserved"], "tmux_new_client": True, **revocation}


def inside_lan(check=None):
    h.require_container()
    os.umask(0o077)
    report = {"ok": False, "phase": "seed", "scope": "Debian13-TCG-three-guest-LAN-01"}
    vms = {}
    try:
        guests = {role: Guest(role, port, lan_network(role)) for role, port in HOSTS.items()}
        gateway, compute, workstation = (guests[role] for role in HOSTS)
        report["boot"] = {}
        report["phase"] = "boot"
        for guest in guests.values():
            with (guest.directory / "qemu.log").open("wb") as errors:
                vms[guest.role] = (subprocess.Popen(guest.qemu, stdout=subprocess.DEVNULL, stderr=errors),
                                   time.monotonic())
            if guest.role == "gateway":
                wait_for_hub(vms[guest.role][0], LAN_PORTS.values())
        identities = {}
        for guest in guests.values():
            record = report["boot"].setdefault(guest.role, {})
            vm, started = vms[guest.role]
            h.wait_for_guest(vm, record, guest.ssh, started)
            guest.provision_files()
            identities[guest.role] = guest.phase(guest.role, report)
        assert len({identity["boot_id"] for identity in identities.values()}) == len(guests)
        gateway_hashes = identities["gateway"]["binary_sha256"]
        assert all(gateway_hashes == identity["binary_sha256"] for identity in identities.values())
        report["phase"] = "fixture-inputs"
        machine_pub = compute.directory / "machine.pub"
        compute.from_guest("/home/dutkit/.ssh/vm_transport.pub", machine_pub)
        gateway.to_guest((machine_pub,), "/root/machine.pub")
        host_pin = gateway.directory / "gateway-known-hosts"
        host_pin.write_text(LAN["gateway"][0] + " " + (gateway.directory / "host.pub").read_text())
        compute.to_guest((host_pin,), "/root/gateway-known-hosts")
        engineer_pub = workstation.directory / "engineer.pub"
        workstation.from_guest("/home/fixture_engineer/.ssh/interactive.pub", engineer_pub)
        assert engineer_pub.read_bytes().split()[:2] != machine_pub.read_bytes().split()[:2]
        compute.to_guest((engineer_pub,), "/root/engineer.pub")
        compute_pin = workstation.directory / "compute-known-hosts"
        compute_pin.write_text(LAN["compute"][0] + " " + (compute.directory / "host.pub").read_text())
        workstation.to_guest((compute_pin,), "/root/compute-known-hosts")
        package_hashes = install_package_inputs(compute)
        gateway_status = gateway.phase("gateway-start", report)
        tokens = ("alice.token",)
        if check == "mcp-lease-ttl":
            gateway.phase("issue-second-tester", report)
            tokens += ("bob.token",)
        for name in tokens:
            token = gateway.directory / name
            gateway.from_guest("/fixture/" + name, token)
            try:
                compute.to_guest((token,), "/fixture/" + name)
            finally:
                token.unlink()
        compute_status = compute.phase("compute-start", report)
        assert compute_status["fixture_packages"]["sha256"] == package_hashes
        stop_evidence = {}
        if check == "reverse-policy":
            gateway.phase("gateway-reverse-policy", report)
            denied = compute.phase("compute-reverse-denial", report)
            policy = gateway.phase("gateway-reverse-policy", report)
            gateway_status["reverse_forwarding_policy"] = {"verified": True, **denied, **policy}
        elif check == "local-forwarding-policy":
            policy = gateway.phase("gateway-local-forwarding-policy", report)
            denied = compute.phase("compute-local-forwarding-denial", report)
            gateway_status["local_forwarding_policy"] = {"verified": True, **policy, **denied}
        elif check == "host-key-mismatch":
            compute.to_guest((workstation.directory / "host.pub",), "/root/mismatched-gateway.pub")
            compute_status["gateway_host_key_mismatch"] = compute.phase("gateway-host-key-mismatch", report)
        elif check == "wrong-client-key":
            compute_status["wrong_client_key"] = compute.phase("wrong-client-key", report)
        elif check == "compute-key-revocation":
            compute_status["key_revocation"] = verify_compute_key_revocation(
                gateway, compute, report, compute_status["generated_unit_sha256"])
        elif check == "local-port-conflict":
            compute_status["local_port_conflict"] = compute.phase("local-port-conflict", report)
        elif check == "tunnel-auth":
            compute_status["tunnel_auth"] = compute.phase("tunnel-auth", report)
        elif check == "mcp-lease-ttl":
            compute_status["mcp_lease_ttl"] = compute.phase("mcp-lease-ttl", report)
        elif check == "mcp-lease-restart":
            before = compute.phase("mcp-acquire-before-restart", report)
            restarted = gateway.phase("mock-daemon-restart", report)
            after = compute.phase("mcp-verify-after-restart", report)
            compute_status["mcp_lease_restart"] = {"verified": True, **before, **restarted, **after}
        elif check == "sftp-policy":
            policy = gateway.phase("gateway-sftp-policy", report)
            denied = compute.phase("compute-sftp-denial", report)
            gateway_status["sftp_policy"] = {"verified": True, **policy, **denied}
        elif check in ("agent-forwarding-policy", "x11-forwarding-policy", "tun-forwarding-policy"):
            kind = check.split("-", 1)[0]
            policy = gateway.phase(f"gateway-{kind}-policy", report)
            denied = compute.phase(f"compute-{kind}-denial", report)
            evidence = gateway.phase("gateway-no-test-tun", report) if kind == "tun" else {}
            gateway_status[f"{kind}_forwarding_policy"] = {"verified": True, **policy, **denied, **evidence}
        if check == "pty-policy":
            policy = gateway.phase("gateway-pty-policy", report)
            denied = compute.phase("compute-pty-denial", report)
            workstation_status = workstation.phase("workstation-pty", report)
            assert workstation_status["engineer_pty_allocated"]
            gateway_status["pty_policy"] = {"verified": True, **policy, **denied}
        else:
            workstation_status = workstation.phase("workstation-connect", report)
        if check == "compute-key-revocation":
            assert workstation_status["mcp_tool_count"] == compute_status["key_revocation"]["after_restore"]["mcp_tool_count"]
        if check == "engineer-outage":
            workstation_status["engineer_outage"] = verify_engineer_tmux(
                workstation, compute, compute, "drop-lan-engineer-ssh", report)
        elif check == "engineer-key-revocation":
            revocation = verify_engineer_tmux(
                workstation, compute, compute, "drop-lan-engineer-ssh", report, revoke_key=True)
            recovered = workstation.phase("workstation-connect", report)
            assert recovered["mcp_tool_count"] == revocation["mcp_tool_count_during_outage"]
            workstation_status["key_revocation"] = {
                **revocation, "mcp_tool_count_after_restore": recovered["mcp_tool_count"],
            }
        elif check == "transport-outage":
            compute_status["transport_outage"] = verify_transport_outage(workstation, compute, report)
        if check is None:
            stop_evidence["after_manual_stop"] = compute.phase("compute-stop-repeat", report)
            stop_evidence["workstation_after_stop"] = workstation.phase("workstation-after-stop", report)
        final_gateway = gateway.phase("gateway-still-running", report)
        same_gateway_pid = final_gateway["gateway_pid"] == gateway_status.pop("gateway_pid")
        assert final_gateway["healthy"] and same_gateway_pid == (check != "mcp-lease-restart")
        report["guest"] = {"ok": True, "binary_sha256": gateway_hashes, "three_guest_lan_01": {
            "verified": True, "distinct_boots": True, "gateway": gateway_status, "compute": compute_status,
            "systemd": {role: identity["systemd"] for role, identity in identities.items()},
            "workstation": workstation_status, "gateway_stayed_healthy_with_same_pid": same_gateway_pid, **stop_evidence,
        }}
        report["phase"] = "complete"
        report["ok"] = True
    except Exception as error:
        report["error"] = type(error).__name__ + ": three-guest LAN acceptance failed"
        # harness.py runs as __main__; this function imports its helper module.
        if isinstance(error, h.ToolFailure):
            report["failed_command"] = error.details
    finally:
        for vm, _ in vms.values():
            if vm.poll() is None:
                vm.terminate()
        for vm, _ in vms.values():
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait(timeout=5)
        report["qemu_stopped"] = len(vms) == len(HOSTS) and all(vm.poll() is not None for vm, _ in vms.values())
        if not report["qemu_stopped"]:
            report["ok"] = False
        Path("/fixture/report.json").write_text(json.dumps(report, indent=2) + "\n")
    return 0 if report["ok"] else 1
