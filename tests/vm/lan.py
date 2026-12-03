"""Two-VM LAN fixture runner; the workstation is the networkless tools container."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time

import harness as h
from lan_guest import LAN


HOSTS = {
    "gateway": (2222, (19010, 19020)),
    "compute": (2223, (19020, 19010)),
}


class Guest:
    def __init__(self, role):
        self.role = role
        self.port, lan_ports = HOSTS[role]
        self.directory = Path("/fixture") / role
        self.directory.mkdir(mode=0o700)
        self.nonce = h.seed_guest(self.directory, self.port, f"dutkit-{role}")
        self.qemu = h.qemu_command(self.directory, self.port, lan_ports, LAN[role][1])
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
        self.to_guest(("/fixture/dutkit", "/fixture/dutkitd", "/opt/vm/guest.py", "/opt/vm/lan_guest.py",
                       "/opt/vm/lab.toml"), "/fixture/")

    def phase(self, phase, report):
        report["phase"] = phase
        result = subprocess.run(self.ssh + [f"python3 -B /fixture/lan_guest.py {self.nonce} {phase}"],
                                capture_output=True, timeout=100)
        if result.returncode:
            # Export only numeric locations, not arbitrary guest diagnostics.
            report["guest_failure_lines"] = [int(x) for x in re.findall(
                rb'File "/fixture/(?:lan_guest|guest)\.py", line (\d+)', result.stderr)]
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


def inside_lan():
    h.require_container()
    os.umask(0o077)
    report = {"ok": False, "phase": "seed", "scope": "Debian13-TCG-two-guest-LAN-01"}
    vms = {}
    try:
        gateway, compute = (Guest(role) for role in HOSTS)
        report["boot"] = {}
        report["phase"] = "boot"
        for guest in (gateway, compute):
            with (guest.directory / "qemu.log").open("wb") as errors:
                vms[guest.role] = (subprocess.Popen(guest.qemu, stdout=subprocess.DEVNULL, stderr=errors),
                                   time.monotonic())
        identities = {}
        for guest in (gateway, compute):
            record = report["boot"].setdefault(guest.role, {})
            vm, started = vms[guest.role]
            h.wait_for_guest(vm, record, guest.ssh, started)
            guest.provision_files()
            identities[guest.role] = guest.phase(guest.role, report)
        assert identities["gateway"]["boot_id"] != identities["compute"]["boot_id"]
        gateway_hashes = identities["gateway"]["binary_sha256"]
        assert gateway_hashes == identities["compute"]["binary_sha256"]
        report["phase"] = "fixture-inputs"
        machine_pub = compute.directory / "machine.pub"
        compute.from_guest("/home/dutkit/.ssh/vm_transport.pub", machine_pub)
        gateway.to_guest((machine_pub,), "/root/machine.pub")
        host_pin = gateway.directory / "gateway-known-hosts"
        host_pin.write_text(LAN["gateway"][0] + " " + (gateway.directory / "host.pub").read_text())
        compute.to_guest((host_pin,), "/root/gateway-known-hosts")
        engineer = compute.directory / "engineer"
        h.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "synthetic-lan-engineer", "-f", str(engineer)])
        compute.to_guest((compute.directory / "engineer.pub",), "/root/engineer.pub")
        package_hashes = install_package_inputs(compute)
        gateway_status = gateway.phase("gateway-start", report)
        token = gateway.directory / "alice.token"
        gateway.from_guest("/fixture/alice.token", token)
        compute.to_guest((token,), "/fixture/alice.token")
        token.unlink()
        compute_status = compute.phase("compute-start", report)
        assert compute_status["fixture_packages"]["sha256"] == package_hashes
        report["phase"] = "workstation-engineer-ssh"
        workstation = h.ssh_command(compute.directory, compute.port, "fixture_engineer", "engineer")
        client = "~/dutkit --endpoint http://127.0.0.1:28765 --token-file ~/alice.token --output json"
        connected = json.loads(h.run(workstation + [f"{client} connect"]).stdout)
        inventory = json.loads(h.run(workstation + [f"{client} devices list"]).stdout)
        assert connected["ok"] and connected["data"]["mcp_compatible"]
        assert inventory["ok"] and len(inventory["data"]) == 1
        repeated = compute.phase("compute-stop-repeat", report)
        final_gateway = gateway.phase("gateway-still-running", report)
        assert final_gateway["healthy"] and final_gateway["gateway_pid"] == gateway_status.pop("gateway_pid")
        report["guest"] = {"ok": True, "binary_sha256": gateway_hashes, "two_guest_lan_01": {
            "verified": True, "distinct_boots": True, "gateway": gateway_status, "compute": compute_status,
            "systemd": {role: identity["systemd"] for role, identity in identities.items()},
            "workstation_engineer_ssh": True, "workstation_inventory_count": len(inventory["data"]),
            "gateway_stayed_healthy_with_same_pid": True, "after_manual_stop": repeated,
        }}
        report["phase"] = "complete"
        report["ok"] = True
    except Exception as error:
        report["error"] = type(error).__name__ + ": two-guest LAN acceptance failed"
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
        report["qemu_stopped"] = len(vms) == 2 and all(vm.poll() is not None for vm, _ in vms.values())
        if not report["qemu_stopped"]:
            report["ok"] = False
        Path("/fixture/report.json").write_text(json.dumps(report, indent=2) + "\n")
    return 0 if report["ok"] else 1
