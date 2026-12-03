"""Generated NAT acceptance inside the unprivileged, networkless tools container."""
import json
import os
from pathlib import Path
import select
import shlex
import stat
import subprocess
import time

import harness as h
from lan import Guest, install_package_inputs, wait_for_hub
from nat_guest import BASTION_IP, LINKS, PACKAGE_FILE, PACKAGES, WORKSTATION, accesses, private_links, roles, sha

HOSTS = {"bastion": 2224, "gateway": 2222, "compute": 2223, "workstation": 2225}
PORTS = {"gateway": 19120, "compute": 19130, "workstation": 19140}


def nat_network(role, case="nat01"):
    if role == "bastion":
        args = []
        for peer in private_links(case):
            args.extend(["-netdev", f"socket,id=link_{peer},listen=127.0.0.1:{PORTS[peer]}",
                         "-device", f"virtio-net-pci,netdev=link_{peer},mac={LINKS[peer][4]}"])
        return args
    return ["-netdev", f"socket,id=private,connect=127.0.0.1:{PORTS[role]}",
            "-device", f"virtio-net-pci,netdev=private,mac={LINKS[role][3]}"]


class NatGuest(Guest):
    script = "nat_guest.py"

    def __init__(self, role, port, case):
        super().__init__(role, port, nat_network(role, case))
        self.case = case

    def phase(self, phase, report):
        return super().phase(phase, report, self.case)


def send_packages(bastion):
    packages = sorted(Path("/opt/vm/nat-packages").iterdir())
    if not 0 < len(packages) <= 24:
        raise ValueError("unexpected nftables package closure")
    total, names, index = 0, set(), {}
    for path in packages:
        match = PACKAGE_FILE.fullmatch(path.name)
        metadata = path.lstat()
        if (match is None or not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1
                or metadata.st_uid not in (0, os.getuid()) or metadata.st_mode & 0o022
                or not 0 < metadata.st_size <= 16 * 1024**2 or match[1] in names):
            raise ValueError("unexpected nftables package input")
        names.add(match[1])
        total += metadata.st_size
        if total > 64 * 1024**2:
            raise ValueError("nftables package closure too large")
        index[path.name] = sha(path)
    if "nftables" not in names:
        raise ValueError("nftables package missing")
    manifest = bastion.directory / "index.json"
    manifest.write_text(json.dumps(index))
    h.run(bastion.ssh + [f"install -d -m 0700 {PACKAGES}"])
    bastion.to_guest([*packages, manifest], str(PACKAGES) + "/")
    h.run(bastion.ssh + ["chmod 0600 " + " ".join(
        str(PACKAGES / filename) for filename in [*index, "index.json"])])
    return index


def provision_network_inputs(guests, case):
    for name, source, target, _ in accesses(case):
        key = guests[source].directory / (name + ".pub")
        guests[source].from_guest("/home/dutkit/.ssh/" + key.name, key)
        guests[target].to_guest((key,), "/root/" + key.name)
    for role in private_links(case):
        targets = [("bastion", BASTION_IP)]
        if role == WORKSTATION[case] and role != "compute":
            targets.append(("compute", LINKS["compute"][0]))
        guest = guests[role]
        pin = guest.directory / "nat-known-hosts"
        pin.write_text("".join(address + " " + (guests[target].directory / "host.pub").read_text()
                               for target, address in targets))
        guest.to_guest((pin,), "/root/nat-known-hosts")
        h.run(guest.ssh + ["install -m 0600 -o dutkit -g dutkit /root/nat-known-hosts /home/dutkit/.ssh/known_hosts"])


def engineer_probe(session, expected):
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
    pid, host, uid, code, payload = response.rstrip(b"\n").split(b"\t", 4)
    assert host == b"dutkit-compute" and uid == b"10005" and int(pid) > 0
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
    command = shlex.join(["python3", "-B", f"/fixture/{workstation.script}", workstation.nonce,
                          "engineer-continuity", workstation.case])
    return subprocess.Popen(workstation.ssh + [command], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL)


def gateway_outage(guests, report, revoke_key=False):
    workstation, gateway, bastion = (guests[role] for role in ("workstation", "gateway", "bastion"))
    report["phase"] = "engineer-continuity-baseline"
    with engineer_session(workstation) as session:
        try:
            pid, before = engineer_probe(session, 0)
            revocation = {}
            if revoke_key:
                removed = bastion.phase("revoke-gateway-key", report)
                try:
                    denied = gateway.phase("probe-revoked-gateway-key", report)
                    report["phase"] = "engineer-continuity-after-revocation"
                    existing_pid, existing = engineer_probe(session, 0)
                    assert existing_pid == pid and existing == before
                    dropped = bastion.phase("drop-gateway-ssh", report)
                    stopped = gateway.phase("check-revoked-gateway-reconnect", report)
                    off = bastion.phase("bastion-mcp-off", report)
                    report["phase"] = "engineer-continuity-outage"
                    outage_pid, during = engineer_probe(session, 5)
                finally:
                    previous_phase = report["phase"]
                    restored = bastion.phase("restore-gateway-key", report)
                    report["phase"] = previous_phase
                revocation = {**removed, **restored, "before_disconnect": {**denied, **existing},
                              **dropped, "reconnect_denied": stopped["reconnect_denied"]}
                started = gateway.phase("gateway-tunnel-restart", report)
            else:
                stopped = gateway.phase("gateway-tunnel-stop", report)
                off = bastion.phase("bastion-mcp-off", report)
                report["phase"] = "engineer-continuity-outage"
                outage_pid, during = engineer_probe(session, 5)
                during["gateway_unit"] = stopped["unit_state"]
                started = gateway.phase("gateway-tunnel-start", report)
            on = bastion.phase("bastion-mcp-on", report)
            report["phase"] = "engineer-continuity-recovery"
            recovered_pid, after = engineer_probe(session, 0)
            assert pid == outage_pid == recovered_pid
            assert before["mcp_tool_count"] == after["mcp_tool_count"]
            assert stopped["mock_daemon_pid"] == started["mock_daemon_pid"]
            session.stdin.close()
            assert session.wait(timeout=10) == 0
        finally:
            if session.poll() is None:
                session.kill()
    return {"verified": True, "same_engineer_session": True, "mock_daemon_pid_unchanged": True,
            **revocation, "before": before, "during": {**during, **off},
            "after": {**after, **on, "gateway_unit": started["unit_state"]}}


def tmux_jump(workstation, phase):
    command = shlex.join(["python3", "-B", f"/fixture/{workstation.script}", workstation.nonce,
                          phase, workstation.case])
    return subprocess.Popen(workstation.ssh + [command], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL)


def engineer_jump_outage(guests, report):
    workstation, compute, bastion = (guests[role] for role in ("workstation", "compute", "bastion"))
    report["phase"] = "tmux-fixture-inputs"
    hashes = install_package_inputs(compute)
    packages = compute.phase("tmux-install", report)
    assert packages["sha256"] == hashes
    with tmux_jump(workstation, "tmux-new") as session:
        try:
            before = compute.phase("tmux-initial", report)
            dropped = bastion.phase("drop-workstation-jump", report)
            report["phase"] = "wait-for-jump-disconnect"
            disconnected_exit = session.wait(timeout=15)
            assert disconnected_exit == 255
            during = compute.phase("compute-mcp-during-jump-outage", report)
            assert during["pane_pid"] == before["pane_pid"]
        finally:
            if session.poll() is None:
                session.kill()
    with tmux_jump(workstation, "tmux-attach") as session:
        try:
            after = compute.phase("tmux-reattached", report)
            assert after["pane_pid"] == before["pane_pid"] and after["client_pid"] != before["client_pid"]
            compute.phase("tmux-detach", report)
            report["phase"] = "wait-for-reattached-jump"
            assert session.wait(timeout=15) == 0
        finally:
            if session.poll() is None:
                session.kill()
    return {"verified": True, **dropped, "disconnected_ssh_exit": disconnected_exit,
            "mcp_tool_count_during_outage": during["mcp_tool_count"], "tmux_pane_pid_unchanged": True,
            "tmux_marker_preserved": after["marker_preserved"], "tmux_new_client": True,
            "tmux_version": packages["version"], "offline_package_sha256": hashes}


def compute_key_revocation(guests, report, expected_unit):
    bastion, compute, workstation = (guests[role] for role in ("bastion", "compute", "workstation"))
    removed = bastion.phase("revoke-compute-key", report)
    try:
        existing = compute.phase("probe-revoked-compute-key", report)
        bastion.phase("forwarding-policy-listeners", report)
        dropped = bastion.phase("drop-compute-ssh", report)
        denied = compute.phase("check-revoked-compute-reconnect", report)
        listeners = bastion.phase("check-listeners-after-compute-drop", report)
    finally:
        previous_phase = report["phase"]
        restored = bastion.phase("restore-compute-key", report)
        report["phase"] = previous_phase
    recovered = compute.phase("recover-compute-key", report)
    assert recovered["unit_sha256"] == expected_unit
    engineer = workstation.phase("engineer", report)
    assert existing["existing_mcp_tool_count"] == recovered["mcp_tool_count"] == engineer["mcp_tool_count"]
    return {"verified": True, **removed, **restored, "before_disconnect": existing,
            "after_disconnect": {**dropped, **denied, **listeners},
            "after_restore": {"mcp_tool_count": recovered["mcp_tool_count"], "engineer_ssh": engineer["generated_jump"],
                              "generated_unit_unchanged": True}}


def engineer_login_key_revocation(guests, report, key):
    workstation, compute, bastion = (guests[role] for role in ("workstation", "compute", "bastion"))
    key_host = bastion if key == "workstation" else compute
    disconnect_phase = "drop-workstation-jump" if key == "workstation" else "drop-engineer-ssh"
    probe_phase = f"probe-revoked-{key}-key"
    report["phase"] = "engineer-continuity-baseline"
    with engineer_session(workstation) as session:
        try:
            pid, before = engineer_probe(session, 0)
            removed = key_host.phase(f"revoke-{key}-key", report)
            try:
                denied = workstation.phase(probe_phase, report)
                report["phase"] = "engineer-continuity-after-key-revocation"
                existing_pid, existing = engineer_probe(session, 0)
                assert existing_pid == pid and existing == before
                dropped = key_host.phase(disconnect_phase, report)
                report["phase"] = "wait-for-revoked-engineer-disconnect"
                disconnected_exit = session.wait(timeout=15)
                assert disconnected_exit == 255
                still_denied = workstation.phase(probe_phase, report)
                during = compute.phase("compute-mcp-probe", report)
                if key == "engineer":
                    dropped.update(bastion.phase("bastion-mcp-on", report))
            finally:
                previous_phase = report["phase"]
                restored = key_host.phase(f"restore-{key}-key", report)
                report["phase"] = previous_phase
        finally:
            if session.poll() is None:
                session.kill()
    after = workstation.phase("engineer", report)
    assert before["mcp_tool_count"] == during["mcp_tool_count"] == after["mcp_tool_count"]
    return {"verified": True, **removed, **restored,
            "before_disconnect": {**denied, **existing, "same_engineer_session": True},
            "after_disconnect": {**dropped, **still_denied, "disconnected_ssh_exit": disconnected_exit,
                                 "compute_mcp_tool_count": during["mcp_tool_count"]},
            "after_restore": {"engineer_ssh": after["generated_jump"], "mcp_tool_count": after["mcp_tool_count"],
                              "inventory_count": after["inventory_count"]}}


def inside_nat(case, nat_fault=None):
    h.require_container()
    os.umask(0o077)
    family, number = case[:-2], case[-2:]
    label = f"{family.upper()}-{number}"
    report = {"ok": False, "phase": "seed", "scope": f"Debian13-TCG-generated-{label}"}
    hosts = {role: port for role, port in HOSTS.items() if role == "bastion" or role in private_links(case)}
    vms = {}
    try:
        guests = {role: NatGuest(role, port, case) for role, port in hosts.items()}
        bastion, compute = (guests[role] for role in ("bastion", "compute"))
        report["boot"], report["phase"] = {}, "boot"
        for guest in guests.values():
            with (guest.directory / "qemu.log").open("wb") as errors:
                vms[guest.role] = (subprocess.Popen(guest.qemu, stdout=subprocess.DEVNULL, stderr=errors),
                                   time.monotonic())
            if guest.role == "bastion":
                wait_for_hub(vms[guest.role][0], [PORTS[role] for role in private_links(case)])
        identities = {}
        for guest in guests.values():
            report["phase"] = f"boot-{guest.role}"
            record = report["boot"].setdefault(guest.role, {})
            vm, started = vms[guest.role]
            try:
                h.wait_for_guest(vm, record, guest.ssh, started)
            except RuntimeError:
                record["qemu_exit_code"] = vm.poll()
                raise
            guest.provision_files()
            identities[guest.role] = guest.phase(guest.role, report)
        assert len({identity["boot_id"] for identity in identities.values()}) == len(guests)
        hashes = identities["compute"]["binary_sha256"]
        assert all(hashes == identity["binary_sha256"] for identity in identities.values())
        report["phase"] = "fixture-inputs"
        provision_network_inputs(guests, case)
        packages = send_packages(bastion)
        bastion_status = bastion.phase("bastion-start", report)
        assert bastion_status.pop("offline_packages") == packages
        gateway_evidence = {}
        gateway = guests.get("gateway")
        if gateway is not None:
            gateway_evidence["gateway"] = gateway.phase("gateway-start", report)
        source = bastion if case == "coloc03" else gateway
        if source is not None:
            tokens = ("alice.token", "observer.token") if case == "coloc03" else ("alice.token",)
            if nat_fault == "mcp-lease-ttl":
                gateway.phase("issue-second-tester", report)
                tokens += ("bob.token",)
            for name in tokens:
                token = source.directory / name
                source.from_guest("/fixture/" + name, token)
                try:
                    compute.to_guest((token,), "/fixture/" + name)
                finally:
                    token.unlink()
        compute_status = compute.phase("compute-start", report)
        negatives = compute.phase("compute-denial", report)
        if gateway is not None:
            negatives.update(gateway.phase("gateway-denial", report))
        if nat_fault == "forwarding-policy":
            bastion.phase("forwarding-policy-listeners", report)
            denied = {role: guests[role].phase(f"forwarding-policy-{role}", report)
                      for role in ("gateway", "compute", "workstation")}
            bastion_status["forwarding_policy"] = {
                "verified": True, "accounts": denied, **bastion.phase("forwarding-policy-listeners", report),
            }
        if nat_fault in ("agent-forwarding-policy", "x11-forwarding-policy", "tun-forwarding-policy"):
            kind = nat_fault.split("-", 1)[0]
            settings = bastion.phase(f"bastion-{kind}-policy", report)
            denied = {role: {**policy, **guests[role].phase(f"{kind}-{role}", report)}
                      for role, policy in settings.items()}
            evidence = bastion.phase("bastion-no-test-tun", report) if kind == "tun" else {}
            bastion_status[f"{kind}_forwarding_policy"] = {"verified": True, "accounts": denied, **evidence}
        if nat_fault == "pty-policy":
            settings = bastion.phase("bastion-pty-policy", report)
            denied = {role: {**policy, **guests[role].phase(f"pty-{role}", report)}
                      for role, policy in settings.items()}
            engineer = guests["workstation"].phase("engineer-pty", report)
            assert engineer["engineer_pty_allocated"]
            bastion_status["pty_policy"] = {"verified": True, "accounts": denied}
        elif WORKSTATION[case] == "compute":
            engineer = compute.phase("local-workstation", report)
        else:
            engineer = guests[WORKSTATION[case]].phase("engineer", report)
        routes = bastion.phase("bastion-verify", report)
        if case == "coloc01":
            compute_status["after_reverse_ssh_stop"] = compute.phase("stop-engineer-tunnel", report)
            routes.update(bastion.phase("bastion-stopped", report))
        if nat_fault == "engineer-outage":
            engineer["engineer_jump_outage"] = engineer_jump_outage(guests, report)
        elif nat_fault == "host-key-mismatch":
            compute.to_guest((gateway.directory / "host.pub",), "/root/mismatched-bastion.pub")
            compute_status["bastion_host_key_mismatch"] = compute.phase("bastion-host-key-mismatch", report)
        elif nat_fault == "local-port-conflict":
            compute_status["local_port_conflict"] = compute.phase("local-port-conflict", report)
        elif nat_fault == "wrong-client-key":
            compute_status["wrong_client_key"] = compute.phase("wrong-client-key", report)
        elif nat_fault == "compute-key-revocation":
            compute_status["key_revocation"] = compute_key_revocation(guests, report, compute_status["unit_sha256"])
        elif nat_fault == "gateway-key-revocation":
            gateway_evidence["gateway"]["key_revocation"] = gateway_outage(guests, report, revoke_key=True)
        elif nat_fault == "workstation-key-revocation":
            engineer["jump_key_revocation"] = engineer_login_key_revocation(guests, report, "workstation")
        elif nat_fault == "engineer-key-revocation":
            engineer["compute_key_revocation"] = engineer_login_key_revocation(guests, report, "engineer")
        elif nat_fault == "mcp-lease-ttl":
            compute_status["mcp_lease_ttl"] = compute.phase("mcp-lease-ttl", report)
        elif nat_fault == "mcp-lease-restart":
            before = compute.phase("mcp-acquire-before-restart", report)
            restarted = gateway.phase("mock-daemon-restart", report)
            listeners = bastion.phase("bastion-mcp-on", report)
            after = compute.phase("mcp-verify-after-restart", report)
            compute_status["mcp_lease_restart"] = {"verified": True, **before, **restarted, **listeners, **after}
        elif nat_fault == "tunnel-auth":
            compute_status["tunnel_auth"] = compute.phase("tunnel-auth", report)
        elif case == "nat03" and nat_fault is None:
            gateway_evidence["gateway_tunnel_outage"] = gateway_outage(guests, report)
        report["guest"] = {"ok": True, "binary_sha256": hashes, f"generated_{family}_{number}": {
            "verified": True, "distinct_boots": True, "roles": {role: roles(case, role) for role in hosts},
            "generated_units_installed_by_fixture": True, "product_nat_apply": False,
            "bastion": {**bastion_status, **routes}, **gateway_evidence, "compute": compute_status,
            "engineer": {**engineer, **negatives}, "offline_package_sha256": packages,
        }}
        report["phase"], report["ok"] = "complete", True
    except Exception as error:
        report["error"] = type(error).__name__ + f": generated {label} acceptance failed"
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
        report["qemu_stopped"] = len(vms) == len(hosts) and all(vm.poll() is not None for vm, _ in vms.values())
        if not report["qemu_stopped"]:
            report["ok"] = False
        Path("/fixture/report.json").write_text(json.dumps(report, indent=2) + "\n")
    return 0 if report["ok"] else 1
