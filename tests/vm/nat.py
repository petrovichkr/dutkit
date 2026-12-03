"""Generated NAT acceptance inside the unprivileged, networkless tools container."""
import json
import os
from pathlib import Path
import stat
import subprocess
import time

import harness as h
from lan import Guest, wait_for_hub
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


def inside_nat(case):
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
        if WORKSTATION[case] == "compute":
            engineer = compute.phase("local-workstation", report)
        else:
            engineer = guests[WORKSTATION[case]].phase("engineer", report)
        routes = bastion.phase("bastion-verify", report)
        if case == "coloc01":
            compute_status["after_reverse_ssh_stop"] = compute.phase("stop-engineer-tunnel", report)
            routes.update(bastion.phase("bastion-stopped", report))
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
