#!/usr/bin/env python3
"""Bounded Debian 13 TCG/systemd acceptance, entirely inside an owned container."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import socket
import stat
import subprocess
import tarfile
import tempfile
import time
import uuid

from image_source import (GUEST_DIRECTORY, GUEST_URL, GUEST_MIRROR_URL,
                          GUEST_SHA512, OfficialHTTPS, copy_checked)

BASE = "debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0"
SOURCE_FILES = ("Dockerfile", "harness.py", "guest.py", "image_source.py", "lab.toml", "lan.py", "lan_guest.py",
                "nat.py", "nat_guest.py")
FIXTURE_PACKAGE_NAMES = ("gcc-14-base", "libc6", "libcap2", "libevent-core-2.1-7t64",
                         "libgcc-s1", "libjemalloc2", "libstdc++6", "libsystemd0", "libtinfo6", "tmux")


def fixture_package_files(root):
    files = sorted(root.iterdir())
    names = []
    total = 0
    if len(files) != len(FIXTURE_PACKAGE_NAMES):
        raise ValueError("fixture package allowlist mismatch")
    for path in files:
        parts = path.name.split("_")
        metadata = path.lstat()
        if (len(parts) != 3 or parts[0] not in FIXTURE_PACKAGE_NAMES or parts[2] != "amd64.deb"
                or re.fullmatch(r"[a-zA-Z0-9.+~:%-]{1,120}", parts[1]) is None
                or not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1
                or metadata.st_uid not in (0, os.getuid()) or metadata.st_mode & 0o022
                or not 0 < metadata.st_size <= 16 * 1024 ** 2):
            raise ValueError("unsafe or unexpected fixture package")
        names.append(parts[0])
        total += metadata.st_size
    if len(set(names)) != len(FIXTURE_PACKAGE_NAMES) or total > 64 * 1024 ** 2:
        raise ValueError("fixture package closure incomplete or over limit")
    return files


def validate_base(value):
    if value != BASE:
        raise ValueError("only the reviewed digest-pinned Debian base is allowed")
    return value


def valid_name(name):
    return re.fullmatch(r"dutkit-vm-[0-9a-f]{32}", name) is not None


def memory_limit_gib(nat):
    # Four QEMU guests need headroom for TCG, overlays and the runner.
    return 5 if nat == "nat03" else 3


NAT_CHECKS = {
    "nat01": ("mcp-lease-ttl", "mcp-lease-restart", "tunnel-auth", "gateway-outage", "engineer-outage"),
    "nat03": ("engineer-outage", "host-key-mismatch", "local-port-conflict",
              "wrong-client-key", "forwarding-policy", "compute-key-revocation", "gateway-key-revocation",
              "workstation-key-revocation", "engineer-key-revocation", "pty-policy",
              "agent-forwarding-policy", "x11-forwarding-policy", "tun-forwarding-policy",
              "mcp-lease-ttl", "mcp-lease-restart", "tunnel-auth"),
}
LAN01_CHECKS = ("reverse-policy", "host-key-mismatch", "wrong-client-key", "local-port-conflict",
                "tunnel-auth", "engineer-outage", "transport-outage", "sftp-policy", "pty-policy",
                "agent-forwarding-policy", "x11-forwarding-policy", "tun-forwarding-policy",
                "mcp-lease-ttl", "mcp-lease-restart", "compute-key-revocation", "engineer-key-revocation",
                "local-forwarding-policy")


def container_command(name, image, require_os_setup=False, require_os_uninstall=False, lan=False, nat=None,
                      coloc02=False, nat_fault=None, lan_check=None):
    if not valid_name(name):
        raise ValueError("invalid task container name")
    if nat not in (None, "nat01", "nat02", "nat03", "coloc01", "coloc03"):
        raise ValueError("unsupported routed topology fixture")
    if nat_fault is not None and nat_fault not in NAT_CHECKS.get(nat, ()):
        raise ValueError("unsupported NAT check selection")
    if lan_check is not None and (lan_check not in LAN01_CHECKS or not lan or nat or coloc02):
        raise ValueError("unsupported LAN-01 check selection")
    memory = memory_limit_gib(nat)
    return ["docker", "create", "--pull=never", "--name", name,
            "--label", "org.dutkit.test=vm", "--label", "org.dutkit.test.uuid=" + name[10:],
            "--network=none", "--cap-drop=ALL", "--security-opt=no-new-privileges",
            "--cgroupns=private", "--ipc=private",
            "--user=10001:10001", f"--memory={memory}g", f"--memory-swap={memory}g",
            "--cpus=2", "--pids-limit=256",
            "--ulimit", "fsize=1073741824:1073741824",
             *(["--env=DUTKIT_VM_REQUIRE_OS_SETUP=1"] if require_os_setup else []),
             *(["--env=DUTKIT_VM_REQUIRE_OS_UNINSTALL=1"] if require_os_uninstall else []), image,
             "python3", "-B", "/opt/vm/harness.py",
             *(["--inside-nat", nat] if nat else
               ["--inside-lan" if lan else "--inside-coloc-02" if coloc02 else "--inside"]),
             *([f"--{nat_fault}"] if nat_fault else []),
             *([f"--{lan_check}"] if lan_check else [])]


def owned_container(record, name):
    labels = record.get("Config", {}).get("Labels", {}) or {}
    return (valid_name(name) and record.get("Name") == "/" + name
            and labels.get("org.dutkit.test") == "vm"
            and labels.get("org.dutkit.test.uuid") == name[10:])


def isolated_container(record, nat=None):
    host = record.get("HostConfig", {})
    return (record.get("Config", {}).get("User") == "10001:10001"
            and not record.get("Mounts") and not host.get("Binds")
            and not host.get("Devices") and not host.get("DeviceRequests")
            and not host.get("Privileged") and not host.get("CapAdd")
            and host.get("NetworkMode") == "none" and not host.get("PortBindings")
            and not host.get("PublishAllPorts") and host.get("PidMode") in ("", None)
            and host.get("IpcMode") == "private" and host.get("CgroupnsMode") == "private"
            and "ALL" in (host.get("CapDrop") or [])
            and any(option.startswith("no-new-privileges") for option in (host.get("SecurityOpt") or []))
            and not any("unconfined" in option for option in (host.get("SecurityOpt") or []))
            and host.get("Memory") == memory_limit_gib(nat) * 1024 ** 3
            and host.get("MemorySwap") == host.get("Memory")
            and host.get("NanoCpus") == 2_000_000_000 and host.get("PidsLimit") == 256)


def qemu_command(directory="/fixture", ssh_port=2222):
    return ["qemu-system-x86_64", "-accel", "tcg", "-cpu", "max", "-m", "768", "-smp", "2",
            "-display", "none", "-serial", f"file:{directory}/serial.log", "-monitor",
            f"unix:{directory}/monitor.sock,server=on,wait=off",
            "-nodefaults", "-device", "VGA", "-no-reboot", "-debugcon", f"file:{directory}/firmware.log",
            "-global", "isa-debugcon.iobase=0x402", "-drive",
            f"file={directory}/overlay.qcow2,if=none,id=os,format=qcow2",
            "-device", "virtio-blk-pci,drive=os", "-drive",
            f"file={directory}/seed.iso,if=none,id=seed,format=raw,readonly=on",
            "-device", "virtio-blk-pci,drive=seed", "-netdev",
            f"user,id=net0,restrict=on,hostfwd=tcp:127.0.0.1:{ssh_port}-:22",
            "-device", "virtio-net-pci,netdev=net0",
            "-object", "rng-builtin,id=rng0", "-device", "virtio-rng-pci,rng=rng0"]


def ssh_command(directory="/fixture", port=2222, login="root", key="client"):
    return ["ssh", "-F", "/dev/null", "-p", str(port), "-i", f"{directory}/{key}",
            "-o", "StrictHostKeyChecking=yes", "-o", f"UserKnownHostsFile={directory}/known_hosts",
            "-o", "GlobalKnownHostsFile=/dev/null", "-o", "IdentitiesOnly=yes",
            "-o", "BatchMode=yes", "-o", "ConnectTimeout=3", "-o", "LogLevel=ERROR",
            f"{login}@127.0.0.1"]


class ToolFailure(RuntimeError):
    def __init__(self, executable, result):
        super().__init__("subprocess failed (output suppressed)")
        self.details = {"executable": executable, "exit_code": result.returncode,
                        "known_errors": [text for text in (
                            "No user exists", "Permission denied", "Could not open",
                            "Host key verification failed", "Connection refused")
                            if text.encode() in result.stderr]}


def run(args, timeout=30, **kwargs):
    result = subprocess.run(args, timeout=timeout, capture_output=True, **kwargs)
    if result.returncode:
        # Commands may involve synthetic credentials: never include output/argv.
        raise ToolFailure(Path(args[0]).name, result)
    return result


def tail_bytes(path, limit):
    with path.open("rb") as stream:
        stream.seek(max(0, path.stat().st_size - limit))
        return stream.read(limit)


def boot_markers(serial, firmware):
    # Export booleans only, never raw firmware/serial or arbitrary matched text.
    return {name: name.encode() in serial + firmware for name in (
        "SeaBIOS", "Booting from Hard Disk", "Booting from DVD/CD", "GRUB",
        "no suitable video mode", "Booting in blind mode", "Linux version",
        "systemd[1]", "cloud-init", "sshd", "Out of memory", "Kernel panic", "No bootable")}


def parse_monitor(data):
    fields = (("status", rb"VM status: (running|paused|shutdown|internal-error)\b"),
              ("instruction_pointer", rb"\b(?:RIP|EIP)=([0-9a-fA-F]{1,16})\b"),
              ("code_segment", rb"\bCS\s*=([0-9a-fA-F]{1,4})\b"))
    return {name: match[1].decode("ascii") for name, pattern in fields
            if (match := re.search(pattern, data))}


def monitor_diagnostics():
    # This socket exists only in the private, networkless container. Never expose
    # a general monitor API or export general registers (which may hold data).
    data = b""
    with socket.socket(socket.AF_UNIX) as monitor:
        monitor.settimeout(1)
        monitor.connect("/fixture/monitor.sock")
        def response():
            output = b""
            deadline = time.monotonic() + 2
            while len(output) < 32768 and time.monotonic() < deadline:
                monitor.settimeout(min(1, max(0.001, deadline - time.monotonic())))
                chunk = monitor.recv(min(4096, 32768 - len(output)))
                if not chunk:
                    break
                output += chunk
                if b"(qemu)" in output:
                    break
            return output
        response()
        for command in (b"info status\n", b"info registers\n"):
            monitor.sendall(command)
            data += response()
    return parse_monitor(data)


def wait_for_guest(vm, report, command=None, started=None):
    started = time.monotonic() if started is None else started
    command = ssh_command() if command is None else command
    deadline = started + 180
    while time.monotonic() < deadline:
        if vm.poll() is not None:
            raise RuntimeError("QEMU exited during boot")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        probe_ok = False
        try:
            result = subprocess.run(command + ["test -f /var/lib/cloud/instance/boot-finished"],
                                    capture_output=True, timeout=min(8, remaining))
            report["last_ssh_exit_code"] = result.returncode
            report["last_ssh_errors"] = [text for text in (
                "Host key verification failed", "Permission denied", "Connection refused",
                "Connection timed out", "Connection closed") if text.encode() in result.stderr]
            probe_ok = result.returncode == 0
        except subprocess.TimeoutExpired:
            # A slow TCG boot can stall one handshake. Only this read-only probe
            # is repeated, never QEMU start or any guest mutation.
            report["last_ssh_exit_code"] = None
            report["last_ssh_errors"] = ["read-only-probe-timeout"]
        if probe_ok:
            report["boot_seconds"] = round(time.monotonic() - started, 2)
            return
        time.sleep(min(1, max(0, deadline - time.monotonic())))
    raise RuntimeError("guest readiness exceeded 180 seconds")


def require_container():
    if os.getuid() != 10001 or not Path("/.dockerenv").is_file():
        raise RuntimeError("internal runner requires the unprivileged fixture container")


def seed_guest(directory, ssh_port, hostname):
    for key in ("client", "host"):
        run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "synthetic-vm-fixture",
             "-f", str(directory / key)])
    public = (directory / "client.pub").read_text().strip()
    host_public = (directory / "host.pub").read_text().strip()
    fixture_id = uuid.uuid4().hex
    (directory / "known_hosts").write_text(f"[127.0.0.1]:{ssh_port} " + host_public + "\n")
    # JSON strings are valid YAML scalars; cloud-init is fixture infrastructure.
    seed = ("#cloud-config\nssh_deletekeys: true\nssh_genkeytypes: []\n"
            "disable_root: false\nssh_pwauth: false\nusers:\n  - name: root\n"
            "    ssh_authorized_keys:\n      - " + json.dumps(public) + "\n"
            "ssh_keys:\n  ed25519_private: " + json.dumps((directory / "host").read_text())
            + "\n  ed25519_public: " + json.dumps(host_public) + "\n"
            "package_update: false\npackage_upgrade: false\n"
            "write_files:\n  - path: /etc/dutkit-vm-fixture\n    permissions: '0600'\n"
            "    content: " + fixture_id + "\n"
            "  - path: /etc/ssh/sshd_config.d/00-fixture.conf\n"
            "    permissions: '0600'\n    content: |\n"
            "      PermitRootLogin prohibit-password\n      PasswordAuthentication no\n"
            "      KbdInteractiveAuthentication no\n      AllowUsers root\n")
    (directory / "user-data").write_text(seed)
    (directory / "meta-data").write_text(f"instance-id: {hostname}\nlocal-hostname: {hostname}\n")
    run(["genisoimage", "-quiet", "-output", str(directory / "seed.iso"), "-volid", "cidata",
         "-joliet", "-rock", str(directory / "user-data"), str(directory / "meta-data")])
    run(["qemu-img", "create", "-f", "qcow2", "-F", "qcow2", "-b",
         "/opt/vm/base.qcow2", str(directory / "overlay.qcow2")])
    return fixture_id


def inside(coloc02=False):
    require_container()
    os.umask(0o077)
    os.chdir("/fixture")
    scope = "Debian13-TCG-generated-COLOC-02" if coloc02 else "Debian13-TCG-manual-systemd-mock"
    report = {"ok": False, "phase": "seed", "scope": scope}
    vm = None
    try:
        fixture_id = seed_guest(Path("/fixture"), 2222, "dutkit-vm")
        report["phase"] = "boot-readiness"
        report["qemu_command"] = qemu_command()
        vm = subprocess.Popen(qemu_command(), stdout=subprocess.DEVNULL,
                              stderr=Path("qemu.log").open("wb"))
        wait_for_guest(vm, report)
        report["phase"] = "guest-product-acceptance"
        run(ssh_command() + ["install -d -m 0700 /fixture"])
        # SCP reuses the exact pinned SSH options, no agent or ambient SSH config.
        options = ssh_command()[1:-1]
        options[options.index("-p")] = "-P"
        run(["scp", *options, "/fixture/dutkit", "/fixture/dutkitd", "/opt/vm/guest.py",
             "/opt/vm/lab.toml", "root@127.0.0.1:/fixture/"], timeout=60)
        if Path("/fixture/release-inputs").is_dir():
            run(["scp", *options, "-r", "/fixture/release-inputs",
                 "root@127.0.0.1:/fixture/"], timeout=60)
        if not coloc02:
            packages = fixture_package_files(Path("/opt/vm/packages"))
            index = [{"file": path.name, "size_bytes": path.stat().st_size,
                      "sha256": hashlib.sha256(path.read_bytes()).hexdigest()} for path in packages]
            Path("/fixture/package-index.json").write_text(json.dumps(index) + "\n")
            report["fixture_package_inputs"] = index
            run(ssh_command() + ["install -d -m 0700 /root/dutkit-vm-packages"])
            run(["scp", *options, *map(str, packages), "root@127.0.0.1:/root/dutkit-vm-packages/"], timeout=60)
            run(["scp", *options, "/fixture/package-index.json",
                 "root@127.0.0.1:/root/dutkit-vm-packages/index.json"], timeout=30)
            run(ssh_command() + ["chmod 0600 /root/dutkit-vm-packages/index.json " +
                                 " ".join("/root/dutkit-vm-packages/" + path.name for path in packages)])
        command = "python3 -B /fixture/guest.py " + fixture_id
        result = run(ssh_command() + [command + (" coloc02" if coloc02 else "")], timeout=240)
        report["guest"] = json.loads(result.stdout)
        if not report["guest"].get("ok"):
            raise RuntimeError("guest product assertions failed")
        if os.environ.get("DUTKIT_VM_REQUIRE_OS_SETUP") == "1" and not report["guest"].get("os_setup", {}).get("verified"):
            raise RuntimeError("required product OS setup was not exercised")
        if os.environ.get("DUTKIT_VM_REQUIRE_OS_UNINSTALL") == "1" and not report["guest"].get("product_os_uninstall", {}).get("verified"):
            raise RuntimeError("required product OS uninstall was not exercised")
        if Path("/fixture/release-inputs").is_dir() and not report["guest"].get("release_switch", {}).get("verified"):
            raise RuntimeError("required product release switch was not exercised")
        if report["guest"].get("os_setup", {}).get("verified") is True:
            report["scope"] = "Debian13-TCG-product-compute-LAN-setup"
        if report["guest"].get("product_os_uninstall", {}).get("verified") is True:
            report["scope"] = "Debian13-TCG-product-compute-LAN-setup-and-uninstall"
        if report["guest"].get("release_switch", {}).get("verified") is True:
            report["scope"] = "Debian13-TCG-private-mock-release-switch"
        installed = report["guest"].get("fixture_packages")
        if installed is not None and installed["sha256"] != {item["file"]: item["sha256"] for item in index}:
            raise RuntimeError("guest fixture package hashes differ from tools image")
        report["ok"] = True
        report["phase"] = "complete"
    except Exception as error:
        report["error"] = type(error).__name__ + ": VM acceptance failed (private values suppressed)"
        if isinstance(error, ToolFailure):
            report["failed_command"] = error.details
        # Only bounded metadata; never export serial/keys, tokens or guest disks.
        report["serial_bytes"] = Path("serial.log").stat().st_size if Path("serial.log").exists() else 0
        serial = tail_bytes(Path("serial.log"), 262144) if Path("serial.log").exists() else b""
        firmware = tail_bytes(Path("firmware.log"), 65536) if Path("firmware.log").exists() else b""
        report["boot_milestones"] = boot_markers(serial, firmware)
        report["qemu_exit_code"] = vm.poll() if vm is not None else None
        if report["phase"] == "boot-readiness" and vm is not None and vm.poll() is None:
            try:
                report["boot_cpu"] = monitor_diagnostics()
            except OSError:
                report["boot_cpu"] = {"unavailable": True}
        qemu_errors = tail_bytes(Path("qemu.log"), 4096) if Path("qemu.log").exists() else b""
        report["qemu_error_categories"] = [text for text in (
            "Permission denied", "Could not access KVM", "failed to initialize",
            "Failed to create chardev", "cannot set up guest memory", "could not load PC BIOS")
            if text.encode() in qemu_errors]
    finally:
        if vm is not None and vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait(timeout=5)
        report["qemu_stopped"] = vm is None or vm.poll() is not None
        report["packages"] = run(["dpkg-query", "-W", "-f=${Package}=${Version}\n",
                                  "qemu-system-x86", "qemu-utils", "openssh-client",
                                  "genisoimage", "python3"]).stdout.decode().splitlines()
        Path("report.json").write_text(json.dumps(report, indent=2) + "\n")
    return 0 if report["ok"] else 1


def archive_files(destination, entries):
    with tarfile.open(destination, "w") as archive:
        for name, path, mode in entries:
            data = path.read_bytes()
            item = tarfile.TarInfo(name)
            item.uid = item.gid = 10001
            item.mode = mode
            item.size = len(data)
            archive.addfile(item, io.BytesIO(data))


def upgrade_fixture_entries(root):
    if root.is_symlink():
        raise ValueError("unsafe frozen upgrade fixture directory")
    root = root.resolve(strict=True)
    if root.stat().st_uid != os.getuid() or root.stat().st_mode & 0o7777 != 0o700:
        raise ValueError("unsafe frozen upgrade fixture directory")
    for subdir in ("baseline", "candidate", "negative"):
        directory = root / subdir
        if (directory.is_symlink() or not directory.is_dir()
                or directory.stat().st_uid != os.getuid()
                or directory.stat().st_mode & 0o7777 != 0o700):
            raise ValueError("unsafe frozen upgrade fixture directory")
    names = ["trust.toml"] + [
        f"{slot}/{name}" for slot in ("baseline", "candidate")
        for name in ("manifest.toml", "manifest.ed25519", "dutkit", "dutkitd")
    ] + [
        f"negative/{tag}.{extension}" for tag in ("arch", "schema")
        for extension in ("toml", "ed25519")
    ]
    entries = []
    for name in names:
        path = root / name
        limit = 128 * 1024 ** 2 if path.name.startswith("dutkit") else 16_384
        if not path.is_file() or path.is_symlink() or path.stat().st_nlink != 1 or path.stat().st_size > limit:
            raise ValueError("unsafe frozen upgrade fixture")
        entries.append(("fixture/release-inputs/" + name, path,
                        0o700 if path.name.startswith("dutkit") else 0o600))
    return entries


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkit", type=Path, required=True)
    parser.add_argument("--dutkitd", type=Path, required=True)
    parser.add_argument("--base-image", type=validate_base, required=True)
    parser.add_argument("--require-os-setup", action="store_true",
                        help="fail rather than accept manual fallback when the new product profile is absent")
    parser.add_argument("--require-os-uninstall", action="store_true",
                        help="fail unless the product uninstall and interruption cases ran")
    parser.add_argument("--upgrade-fixtures", type=Path,
                        help="run the private upgrade suite with two independently signed frozen pairs")
    topology = parser.add_mutually_exclusive_group()
    topology.add_argument("--lan-01", action="store_true",
                          help="require actual compute setup on a three-guest isolated LAN")
    lan_checks = parser.add_mutually_exclusive_group()
    lan_checks.add_argument("--lan-reverse-policy", dest="lan_check", action="store_const", const="reverse-policy",
                            help="with --lan-01, verify gateway rejects reverse forwarding")
    lan_checks.add_argument("--lan-host-key-mismatch", dest="lan_check", action="store_const", const="host-key-mismatch",
                            help="with --lan-01, verify gateway host key rejection and recovery")
    lan_checks.add_argument("--lan-wrong-client-key", dest="lan_check", action="store_const", const="wrong-client-key",
                            help="with --lan-01, verify compute client key rejection and recovery")
    lan_checks.add_argument("--lan-local-port-conflict", dest="lan_check", action="store_const",
                            const="local-port-conflict",
                            help="with --lan-01, verify the installed unit fails on an occupied local port")
    lan_checks.add_argument("--lan-tunnel-auth", dest="lan_check", action="store_const", const="tunnel-auth",
                            help="with --lan-01, verify MCP and HTTP authentication through the installed tunnel")
    lan_checks.add_argument("--lan-engineer-outage", dest="lan_check", action="store_const", const="engineer-outage",
                            help="with --lan-01, verify tmux reattachment after the engineer SSH connection drops")
    lan_checks.add_argument("--lan-transport-outage", dest="lan_check", action="store_const", const="transport-outage",
                            help="with --lan-01, verify MCP recovery within the same engineer SSH session")
    lan_checks.add_argument("--lan-sftp-policy", dest="lan_check", action="store_const", const="sftp-policy",
                            help="with --lan-01, verify gateway denies SFTP for the compute machine account")
    lan_checks.add_argument("--lan-pty-policy", dest="lan_check", action="store_const", const="pty-policy",
                            help="with --lan-01, verify gateway denies machine PTY and compute allows engineer PTY")
    lan_checks.add_argument("--lan-agent-forwarding-policy", dest="lan_check", action="store_const",
                            const="agent-forwarding-policy",
                            help="with --lan-01, verify gateway denies compute agent forwarding")
    lan_checks.add_argument("--lan-x11-forwarding-policy", dest="lan_check", action="store_const",
                            const="x11-forwarding-policy",
                            help="with --lan-01, verify gateway denies compute X11 forwarding")
    lan_checks.add_argument("--lan-tun-forwarding-policy", dest="lan_check", action="store_const",
                            const="tun-forwarding-policy",
                            help="with --lan-01, verify gateway denies compute TUN forwarding")
    lan_checks.add_argument("--lan-mcp-lease-ttl", dest="lan_check", action="store_const", const="mcp-lease-ttl",
                            help="with --lan-01, verify MCP lease contention and expiry through the installed tunnel")
    lan_checks.add_argument("--lan-mcp-lease-restart", dest="lan_check", action="store_const", const="mcp-lease-restart",
                            help="with --lan-01, verify MCP lease invalidation after a mock daemon restart")
    lan_checks.add_argument("--lan-compute-key-revocation", dest="lan_check", action="store_const",
                            const="compute-key-revocation",
                            help="with --lan-01, verify compute SSH key revocation and tunnel recovery")
    lan_checks.add_argument("--lan-engineer-key-revocation", dest="lan_check", action="store_const",
                            const="engineer-key-revocation",
                            help="with --lan-01, verify engineer key revocation and tmux reattachment")
    lan_checks.add_argument("--lan-local-forwarding-policy", dest="lan_check", action="store_const",
                            const="local-forwarding-policy",
                            help="with --lan-01, verify compute local forwarding is restricted to the MCP port")
    topology.add_argument("--nat-01", action="store_true",
                          help="run generated SSH units and policies behind two isolated guest NATs")
    topology.add_argument("--nat-02", action="store_true",
                          help="run generated NAT transport with workstation and compute co-located")
    topology.add_argument("--nat-03", action="store_true",
                          help="run generated NAT transport with all four roles on separate guests")
    fault = parser.add_mutually_exclusive_group()
    fault.add_argument("--engineer-outage", dest="nat_fault", action="store_const", const="engineer-outage",
                       help="with --nat-01 or --nat-03, test loss and recovery of the engineer jump")
    fault.add_argument("--host-key-mismatch", dest="nat_fault", action="store_const", const="host-key-mismatch",
                       help="with --nat-03, test bastion host key rejection and recovery")
    fault.add_argument("--local-port-conflict", dest="nat_fault", action="store_const", const="local-port-conflict",
                       help="with --nat-03, test compute local port conflict and recovery")
    fault.add_argument("--wrong-client-key", dest="nat_fault", action="store_const", const="wrong-client-key",
                       help="with --nat-03, test rejection of an unauthorized compute key and recovery")
    fault.add_argument("--forwarding-policy", dest="nat_fault", action="store_const", const="forwarding-policy",
                       help="with --nat-03, verify that bastion denies SFTP and unauthorized forwards")
    fault.add_argument("--compute-key-revocation", dest="nat_fault", action="store_const", const="compute-key-revocation",
                       help="with --nat-03, verify compute key revocation and separate session termination")
    fault.add_argument("--gateway-key-revocation", dest="nat_fault", action="store_const", const="gateway-key-revocation",
                       help="with --nat-03, verify gateway key revocation and separate session termination")
    fault.add_argument("--workstation-key-revocation", dest="nat_fault", action="store_const",
                       const="workstation-key-revocation",
                       help="with --nat-03, verify jump key revocation and separate session termination")
    fault.add_argument("--engineer-key-revocation", dest="nat_fault", action="store_const", const="engineer-key-revocation",
                       help="with --nat-03, verify engineer key revocation on compute")
    fault.add_argument("--pty-policy", dest="nat_fault", action="store_const", const="pty-policy",
                       help="with --nat-03, verify bastion rejects machine PTYs and compute allows the engineer PTY")
    fault.add_argument("--agent-forwarding-policy", dest="nat_fault", action="store_const",
                       const="agent-forwarding-policy",
                       help="with --nat-03, verify bastion denies agent forwarding for machine accounts")
    fault.add_argument("--x11-forwarding-policy", dest="nat_fault", action="store_const",
                       const="x11-forwarding-policy",
                       help="with --nat-03, verify bastion denies X11 forwarding for machine accounts")
    fault.add_argument("--tun-forwarding-policy", dest="nat_fault", action="store_const",
                       const="tun-forwarding-policy",
                       help="with --nat-03, verify bastion denies TUN forwarding for machine accounts")
    fault.add_argument("--mcp-lease-ttl", dest="nat_fault", action="store_const", const="mcp-lease-ttl",
                       help="with --nat-01 or --nat-03, verify MCP lease contention and expiry through the generated tunnel")
    fault.add_argument("--mcp-lease-restart", dest="nat_fault", action="store_const", const="mcp-lease-restart",
                       help="with --nat-01 or --nat-03, verify MCP lease invalidation after a mock daemon restart")
    fault.add_argument("--tunnel-auth", dest="nat_fault", action="store_const", const="tunnel-auth",
                       help="with --nat-01 or --nat-03, verify MCP and HTTP authentication through the generated tunnel")
    fault.add_argument("--gateway-outage", dest="nat_fault", action="store_const", const="gateway-outage",
                       help="with --nat-01, verify MCP recovery within one engineer SSH session")
    topology.add_argument("--coloc-01", action="store_true",
                          help="run generated transport with gateway and compute co-located")
    topology.add_argument("--coloc-02", action="store_true",
                          help="verify the generated all-local topology, authentication and leases")
    topology.add_argument("--coloc-03", action="store_true",
                          help="verify generated transport with bastion and gateway co-located")
    args = parser.parse_args()
    if args.lan_check and not args.lan_01:
        parser.error(f"--lan-{args.lan_check} requires --lan-01")
    nat_case = next((case for case, enabled in (("nat01", args.nat_01), ("nat02", args.nat_02),
                                                ("nat03", args.nat_03), ("coloc01", args.coloc_01),
                                                ("coloc03", args.coloc_03)) if enabled), None)
    if args.nat_fault and args.nat_fault not in NAT_CHECKS.get(nat_case, ()):
        supported = [f"--{case[:-2]}-{case[-2:]}" for case, checks in NAT_CHECKS.items() if args.nat_fault in checks]
        parser.error(f"--{args.nat_fault} requires {' or '.join(supported)}")
    if (args.lan_01 or nat_case or args.coloc_02) and (
        args.upgrade_fixtures or args.require_os_setup or args.require_os_uninstall
    ):
        parser.error("topology acceptance uses a separate run")
    if args.upgrade_fixtures is not None and (args.require_os_setup or args.require_os_uninstall):
        parser.error("release switch acceptance uses a separate guest run")
    os.umask(0o077)
    temporary_parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    owned = Path(tempfile.mkdtemp(prefix="dutkit-vm-", dir=temporary_parent))
    name = "dutkit-vm-" + uuid.uuid4().hex
    image = name + ":tools"
    report = {"ok": False, "phase": "freeze-inputs", "private_artifacts": str(owned),
              "guest_url": GUEST_URL, "guest_sha512": GUEST_SHA512, "base_image": args.base_image,
              "allowed_guest_mirror_url": GUEST_MIRROR_URL,
              "require_os_setup": args.require_os_setup,
              "require_os_uninstall": args.require_os_uninstall,
              "require_three_guest_lan": args.lan_01,
              "require_generated_nat_01": args.nat_01,
              "require_generated_nat_02": args.nat_02,
              "require_generated_nat_03": args.nat_03,
              "require_generated_coloc_01": args.coloc_01,
              "require_generated_coloc_02": args.coloc_02,
              "require_generated_coloc_03": args.coloc_03,
              "not_verified": ["full-os-installer", "compute-os-setup", "generated-unit-execution", "release-trust",
                               "physical-hardware", "udev-device-behavior", "ARM", "full-stage-E"]}
    created = False
    try:
        report["binary_sha256"] = {}
        for binary in ("dutkit", "dutkitd"):
            source = getattr(args, binary).resolve(strict=True)
            if not source.is_file():
                raise ValueError("binary is not a regular file")
            shutil.copyfile(source, owned / binary)
            report["binary_sha256"][binary] = hashlib.sha256((owned / binary).read_bytes()).hexdigest()
        source = Path(__file__).resolve().parent
        context = owned / "context.tar"
        archive_files(context, [(file, source / file, 0o644) for file in SOURCE_FILES])
        report["source_sha256"] = {file: hashlib.sha256((source / file).read_bytes()).hexdigest()
                                   for file in SOURCE_FILES}
        report["phase"] = "build-tools-and-download-official-image"
        report["docker_server_version"] = json.loads(run(
            ["docker", "version", "--format", "{{json .Server.Version}}"]
        ).stdout)
        # Explicit base must already exist: never silently pull a different image.
        run(["docker", "image", "inspect", args.base_image])
        with context.open("rb") as stream:
            built = subprocess.run(["docker", "build", "--force-rm", "--pull=false", "--build-arg",
                                    "BASE_IMAGE=" + args.base_image, "--label", "org.dutkit.test=vm",
                                    "--label", "org.dutkit.test.uuid=" + name[10:], "-t", image, "-"],
                                   stdin=stream, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=900)
        (owned / "build.log").write_bytes(built.stdout)
        if built.returncode:
            raise RuntimeError("tools image build failed; see private build.log")
        report["tools_image"] = json.loads(run(["docker", "image", "inspect", image]).stdout)[0]["Id"]
        command = container_command(name, report["tools_image"], require_os_setup=args.require_os_setup,
                                    require_os_uninstall=args.require_os_uninstall, lan=args.lan_01, nat=nat_case,
                                    coloc02=args.coloc_02, nat_fault=args.nat_fault,
                                    lan_check=args.lan_check)
        report["create_command"] = command
        run(command)
        created = True
        record = json.loads(run(["docker", "inspect", name]).stdout)[0]
        if not owned_container(record, name) or not isolated_container(record, nat_case):
            raise RuntimeError("actual container isolation does not match the reviewed policy")
        report["container_isolation_verified"] = True
        payload = owned / "payload.tar"
        entries = [("fixture/" + binary, owned / binary, 0o700) for binary in ("dutkit", "dutkitd")]
        if args.upgrade_fixtures is not None:
            entries.extend(upgrade_fixture_entries(args.upgrade_fixtures))
        archive_files(payload, entries)
        with payload.open("rb") as stream:
            run(["docker", "cp", "--archive", "-", name + ":/"], stdin=stream)
        report["phase"] = "VM-execution"
        attached = subprocess.run(["docker", "start", "--attach", name], capture_output=True, timeout=900)
        # Export exactly one allowlisted nonsecret report, never a fixture directory.
        run(["docker", "cp", name + ":/fixture/report.json", str(owned / "guest-report.json")])
        report["vm"] = json.loads((owned / "guest-report.json").read_text())
        state = json.loads(run(["docker", "inspect", name]).stdout)[0]
        report["container_state"] = {key: state["State"][key] for key in ("ExitCode", "OOMKilled")}
        if attached.returncode or state["State"]["ExitCode"] or state["State"]["OOMKilled"] or not report["vm"]["ok"]:
            raise RuntimeError("VM acceptance failed")
        if report["vm"]["guest"]["binary_sha256"] != report["binary_sha256"]:
            raise RuntimeError("guest binary hashes do not match frozen inputs")
        if args.lan_01 and report["vm"]["guest"].get("three_guest_lan_01", {}).get("verified") is not True:
            raise RuntimeError("required three-guest LAN-01 acceptance was not exercised")
        if args.lan_01:
            lan01 = report["vm"]["guest"]["three_guest_lan_01"]
            if args.lan_check == "reverse-policy" and not lan01["gateway"]["reverse_forwarding_policy"]["verified"]:
                raise RuntimeError("required LAN-01 reverse forwarding check was not exercised")
            if args.lan_check == "host-key-mismatch" and not lan01["compute"]["gateway_host_key_mismatch"]["verified"]:
                raise RuntimeError("required LAN-01 host key mismatch was not exercised")
            if args.lan_check == "wrong-client-key" and not lan01["compute"]["wrong_client_key"]["verified"]:
                raise RuntimeError("required LAN-01 wrong client key was not exercised")
            if args.lan_check == "local-port-conflict" and not lan01["compute"]["local_port_conflict"]["verified"]:
                raise RuntimeError("required LAN-01 local port conflict was not exercised")
            if args.lan_check == "tunnel-auth" and not lan01["compute"]["tunnel_auth"]["verified"]:
                raise RuntimeError("required LAN-01 tunnel authentication was not exercised")
            if args.lan_check == "engineer-outage" and not lan01["workstation"]["engineer_outage"]["verified"]:
                raise RuntimeError("required LAN-01 engineer outage was not exercised")
            if args.lan_check == "transport-outage" and not lan01["compute"]["transport_outage"]["verified"]:
                raise RuntimeError("required LAN-01 transport outage was not exercised")
            if args.lan_check == "sftp-policy" and not lan01["gateway"]["sftp_policy"]["verified"]:
                raise RuntimeError("required LAN-01 SFTP denial was not exercised")
            if args.lan_check == "pty-policy" and not lan01["gateway"]["pty_policy"]["verified"]:
                raise RuntimeError("required LAN-01 PTY policy was not exercised")
            if args.lan_check == "agent-forwarding-policy" and not lan01["gateway"]["agent_forwarding_policy"]["verified"]:
                raise RuntimeError("required LAN-01 agent forwarding policy was not exercised")
            if args.lan_check == "x11-forwarding-policy" and not lan01["gateway"]["x11_forwarding_policy"]["verified"]:
                raise RuntimeError("required LAN-01 X11 forwarding policy was not exercised")
            if args.lan_check == "tun-forwarding-policy" and not lan01["gateway"]["tun_forwarding_policy"]["verified"]:
                raise RuntimeError("required LAN-01 TUN forwarding policy was not exercised")
            if args.lan_check == "mcp-lease-ttl" and not lan01["compute"]["mcp_lease_ttl"]["verified"]:
                raise RuntimeError("required LAN-01 MCP lease and TTL check was not exercised")
            if args.lan_check == "mcp-lease-restart" and not lan01["compute"]["mcp_lease_restart"]["verified"]:
                raise RuntimeError("required LAN-01 MCP lease restart check was not exercised")
            if args.lan_check == "compute-key-revocation" and not lan01["compute"]["key_revocation"]["verified"]:
                raise RuntimeError("required LAN-01 compute key revocation was not exercised")
            if args.lan_check == "engineer-key-revocation" and not lan01["workstation"]["key_revocation"]["verified"]:
                raise RuntimeError("required LAN-01 engineer key revocation was not exercised")
            if args.lan_check == "local-forwarding-policy" and not lan01["gateway"]["local_forwarding_policy"]["verified"]:
                raise RuntimeError("required LAN-01 local forwarding policy was not exercised")
            for case in ("generated-unit-execution", "compute-os-setup"):
                report["not_verified"].remove(case)
            report["not_verified"].extend(("product-gateway-provisioning", "distributed-NAT-or-co-location"))
        if args.coloc_02:
            if report["vm"]["guest"].get("generated_coloc_02", {}).get("verified") is not True:
                raise RuntimeError("required generated COLOC-02 acceptance was not exercised")
            report["not_verified"].extend(("product-gateway-provisioning", "distributed-SSH-transport"))
        if nat_case:
            family, number = nat_case[:-2], nat_case[-2:]
            topology = report["vm"]["guest"].get(f"generated_{family}_{number}", {})
            if topology.get("verified") is not True:
                raise RuntimeError("required generated topology acceptance was not exercised")
            nat03 = report["vm"]["guest"].get("generated_nat_03", {})
            if args.nat_fault == "engineer-outage" and not topology["engineer"]["engineer_jump_outage"]["verified"]:
                raise RuntimeError("required NAT engineer outage was not exercised")
            if args.nat_fault == "host-key-mismatch" and not nat03["compute"]["bastion_host_key_mismatch"]["verified"]:
                raise RuntimeError("required NAT-03 host key mismatch was not exercised")
            if args.nat_fault == "local-port-conflict" and not nat03["compute"]["local_port_conflict"]["verified"]:
                raise RuntimeError("required NAT-03 local port conflict was not exercised")
            if args.nat_fault == "wrong-client-key" and not nat03["compute"]["wrong_client_key"]["verified"]:
                raise RuntimeError("required NAT-03 wrong client key was not exercised")
            if args.nat_fault == "forwarding-policy" and not nat03["bastion"]["forwarding_policy"]["verified"]:
                raise RuntimeError("required NAT-03 forwarding policy was not exercised")
            if args.nat_fault == "compute-key-revocation" and not nat03["compute"]["key_revocation"]["verified"]:
                raise RuntimeError("required NAT-03 compute key revocation was not exercised")
            if args.nat_fault == "gateway-key-revocation" and not nat03["gateway"]["key_revocation"]["verified"]:
                raise RuntimeError("required NAT-03 gateway key revocation was not exercised")
            if args.nat_fault == "workstation-key-revocation" and not nat03["engineer"]["jump_key_revocation"]["verified"]:
                raise RuntimeError("required NAT-03 workstation jump key revocation was not exercised")
            if args.nat_fault == "engineer-key-revocation" and not nat03["engineer"]["compute_key_revocation"]["verified"]:
                raise RuntimeError("required NAT-03 engineer key revocation was not exercised")
            if args.nat_fault == "pty-policy" and not nat03["bastion"]["pty_policy"]["verified"]:
                raise RuntimeError("required NAT-03 PTY policy was not exercised")
            if args.nat_fault == "agent-forwarding-policy" and not nat03["bastion"]["agent_forwarding_policy"]["verified"]:
                raise RuntimeError("required NAT-03 agent forwarding policy was not exercised")
            if args.nat_fault == "x11-forwarding-policy" and not nat03["bastion"]["x11_forwarding_policy"]["verified"]:
                raise RuntimeError("required NAT-03 X11 forwarding policy was not exercised")
            if args.nat_fault == "tun-forwarding-policy" and not nat03["bastion"]["tun_forwarding_policy"]["verified"]:
                raise RuntimeError("required NAT-03 TUN forwarding policy was not exercised")
            if args.nat_fault == "mcp-lease-ttl" and not topology["compute"]["mcp_lease_ttl"]["verified"]:
                raise RuntimeError("required NAT MCP lease and TTL check was not exercised")
            if args.nat_fault == "mcp-lease-restart" and not topology["compute"]["mcp_lease_restart"]["verified"]:
                raise RuntimeError("required NAT MCP lease restart check was not exercised")
            if args.nat_fault == "tunnel-auth" and not topology["compute"]["tunnel_auth"]["verified"]:
                raise RuntimeError("required NAT tunnel authentication check was not exercised")
            if args.nat_fault == "gateway-outage" and not topology["gateway_tunnel_outage"]["verified"]:
                raise RuntimeError("required NAT gateway tunnel outage was not exercised")
            report["not_verified"].remove("generated-unit-execution")
            report["not_verified"].append("product-nat-apply")
            report["not_verified"].extend(
                f"generated-{other[:-2].upper()}-{other[-2:]}"
                for other in ("nat01", "nat02", "nat03", "coloc01", "coloc02", "coloc03") if other != nat_case
            )
        if report["vm"]["guest"].get("generated_transport", {}).get("byte_exact_generated_files") is True:
            report["not_verified"].remove("generated-unit-execution")
            report["not_verified"].append("distributed-generated-unit-deployment")
        if report["vm"]["guest"].get("os_setup", {}).get("verified") is True:
            report["not_verified"].remove("compute-os-setup")
        report["ok"] = True
        report["phase"] = "complete"
    except Exception as error:
        report["error"] = type(error).__name__ + ": bounded VM acceptance failed"
        if isinstance(error, ToolFailure):
            report["failed_command"] = error.details
    finally:
        if created:
            try:
                record = json.loads(run(["docker", "inspect", name]).stdout)[0]
                if not owned_container(record, name):
                    raise RuntimeError("refusing cleanup without exact owned labels")
                run(["docker", "rm", "--force", name])
                report["container_removed"] = True
            except Exception:
                report["ok"] = False
                report["cleanup_error"] = "owned-container cleanup failed; manual label review required"
        (owned / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps({"ok": report["ok"], "report": str(owned / "report.json"),
                          "phase": report["phase"]}), flush=True)
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    if os.sys.argv[1:] == ["--inside"]:
        raise SystemExit(inside())
    elif os.sys.argv[1:] == ["--inside-coloc-02"]:
        raise SystemExit(inside(coloc02=True))
    elif os.sys.argv[1:] in (["--inside-lan"], *(["--inside-lan", f"--{check}"] for check in LAN01_CHECKS)):
        from lan import inside_lan
        raise SystemExit(inside_lan(check=os.sys.argv[2][2:] if len(os.sys.argv) == 3 else None))
    elif os.sys.argv[1:2] == ["--inside-nat"] and os.sys.argv[2:] in (
        ["nat01"], ["nat02"], ["nat03"], ["coloc01"], ["coloc03"],
        *([case, f"--{check}"] for case, checks in NAT_CHECKS.items() for check in checks),
    ):
        from nat import inside_nat
        raise SystemExit(inside_nat(os.sys.argv[2], nat_fault=os.sys.argv[3][2:] if len(os.sys.argv) == 4 else None))
    else:
        raise SystemExit(main())
