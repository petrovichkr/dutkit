"""NAT-01 orchestration inside the unprivileged, networkless tools container."""
import json
import os
from pathlib import Path
import stat
import subprocess
import time

import harness as h
from lan import Guest, wait_for_hub
from nat_guest import ACCESS, BASTION_IP, LINKS, PACKAGE_FILE, PACKAGES, sha

HOSTS = {"bastion": 2224, "gateway": 2222, "compute": 2223}
PORTS = {"gateway": 19120, "compute": 19130}


def nat_network(role):
    if role == "bastion":
        args = []
        for peer, port in PORTS.items():
            args.extend(["-netdev", f"socket,id=link_{peer},listen=127.0.0.1:{port}",
                         "-device", f"virtio-net-pci,netdev=link_{peer},mac={LINKS[peer][4]}"])
        return args
    return ["-netdev", f"socket,id=private,connect=127.0.0.1:{PORTS[role]}",
            "-device", f"virtio-net-pci,netdev=private,mac={LINKS[role][3]}"]


class NatGuest(Guest):
    script = "nat_guest.py"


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


def provision_network_inputs(guests):
    for name, source, target, _ in ACCESS:
        key = guests[source].directory / (name + ".pub")
        guests[source].from_guest("/home/dutkit/.ssh/" + key.name, key)
        guests[target].to_guest((key,), "/root/" + key.name)
    for role, targets in (("gateway", (("bastion", BASTION_IP), ("compute", LINKS["compute"][0]))),
                          ("compute", (("bastion", BASTION_IP),))):
        guest = guests[role]
        pin = guest.directory / "nat-known-hosts"
        pin.write_text("".join(address + " " + (guests[target].directory / "host.pub").read_text()
                               for target, address in targets))
        guest.to_guest((pin,), "/root/nat-known-hosts")
        h.run(guest.ssh + ["install -m 0600 -o dutkit -g dutkit /root/nat-known-hosts /home/dutkit/.ssh/known_hosts"])


def inside_nat():
    h.require_container()
    os.umask(0o077)
    report = {"ok": False, "phase": "seed", "scope": "Debian13-TCG-generated-NAT-01"}
    vms = {}
    try:
        guests = {role: NatGuest(role, port, nat_network(role)) for role, port in HOSTS.items()}
        bastion, gateway, compute = guests.values()
        report["boot"], report["phase"] = {}, "boot"
        for guest in guests.values():
            with (guest.directory / "qemu.log").open("wb") as errors:
                vms[guest.role] = (subprocess.Popen(guest.qemu, stdout=subprocess.DEVNULL, stderr=errors),
                                   time.monotonic())
            if guest.role == "bastion":
                wait_for_hub(vms[guest.role][0], PORTS.values())
        identities = {}
        for guest in guests.values():
            record = report["boot"].setdefault(guest.role, {})
            vm, started = vms[guest.role]
            h.wait_for_guest(vm, record, guest.ssh, started)
            guest.provision_files()
            identities[guest.role] = guest.phase(guest.role, report)
        assert len({identity["boot_id"] for identity in identities.values()}) == len(guests)
        hashes = identities["gateway"]["binary_sha256"]
        assert all(hashes == identity["binary_sha256"] for identity in identities.values())
        report["phase"] = "fixture-inputs"
        provision_network_inputs(guests)
        packages = send_packages(bastion)
        bastion_status = bastion.phase("bastion-start", report)
        assert bastion_status.pop("offline_packages") == packages
        gateway_status = gateway.phase("gateway-start", report)
        token = gateway.directory / "alice.token"
        gateway.from_guest("/fixture/alice.token", token)
        compute.to_guest((token,), "/fixture/alice.token")
        token.unlink()
        compute_status = compute.phase("compute-start", report)
        routes = bastion.phase("bastion-verify", report)
        engineer = gateway.phase("engineer", report)
        negatives = compute.phase("compute-denial", report)
        report["guest"] = {"ok": True, "binary_sha256": hashes, "generated_nat_01": {
            "verified": True, "distinct_boots": True, "roles": {"gateway": ["gateway", "workstation"],
            "compute": ["compute"], "bastion": ["bastion"]},
            "generated_units_installed_by_fixture": True, "product_nat_apply": False,
            "bastion": {**bastion_status, **routes}, "gateway": gateway_status, "compute": compute_status,
            "engineer": {**engineer, **negatives}, "offline_package_sha256": packages,
        }}
        report["phase"], report["ok"] = "complete", True
    except Exception as error:
        report["error"] = type(error).__name__ + ": generated NAT-01 acceptance failed"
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
