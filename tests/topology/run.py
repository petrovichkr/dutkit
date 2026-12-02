#!/usr/bin/env python3
"""Disposable Debian/OpenSSH LAN/NAT/co-location acceptance; no host configuration."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import signal
import subprocess
import tarfile
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
LABEL = "org.dutkit.test=topology"


def base_image(value):
    if not re.fullmatch(r"debian:13-slim@sha256:[0-9a-f]{64}", value):
        raise ValueError("requires exact debian:13-slim@sha256 digest")
    return value


def owned_name(value):
    if not re.fullmatch(r"dutkit-topology-[0-9a-f]{32}-(workstation|compute|gateway|bastion|lan|public|private-(gateway|compute|workstation)|router-(gateway|compute|workstation|public))", value):
        raise ValueError("not an owned topology resource name")
    return value


def build_context(root):
    if (root / "Dockerfile").is_symlink():
        raise ValueError("symlink Dockerfile is forbidden")
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as archive:
        data = (root / "Dockerfile").read_bytes()
        item = tarfile.TarInfo("Dockerfile")
        item.size = len(data)
        item.mode = 0o644
        archive.addfile(item, io.BytesIO(data))
    return out.getvalue()


def create_command(name, image, network):
    owned_name(name)
    args = ["docker", "create", "--pull=never", "--name", name, "--hostname", name.rsplit("-", 1)[1],
            "--network", network, "--label", LABEL, "--security-opt=no-new-privileges",
            "--pids-limit=128", "--memory=512m", "--cpus=1", "--env", "TOKIO_WORKER_THREADS=2"]
    for key in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"):
        args += ["--env", key + "=", "--env", key.lower() + "="]
    return args + [image]


def ssh(user, host, key=None, known="/fixture/known_hosts"):
    return ["ssh", "-F", "/dev/null", "-i", key or "/fixture/" + user,
            "-o", "UserKnownHostsFile=" + known, "-o", "StrictHostKeyChecking=yes",
            "-o", "ConnectionAttempts=1", "-o", "ConnectTimeout=5", "-o", "BatchMode=yes",
            "-o", "IdentitiesOnly=yes", "-o", "ExitOnForwardFailure=yes",
            "-o", "ServerAliveInterval=2", "-o", "ServerAliveCountMax=2", user + "@" + host]


def command(args, *, data=None, expected=0, timeout=30):
    result = subprocess.run(args, input=data, capture_output=True, timeout=timeout)
    if expected is not None and result.returncode != expected:
        # Commands contain paths, never bearer/key values. Redact even unexpected
        # diagnostic credential reflection; never retain stdout on failure.
        diagnostic = result.stderr.decode(errors="replace")[-2000:]
        diagnostic = re.sub(r"[0-9a-fA-F]{64}", "[REDACTED]", diagnostic)
        diagnostic = re.sub(r"(?i)Bearer\s+\S+", "Bearer [REDACTED]", diagnostic)
        if "PRIVATE KEY" in diagnostic:
            diagnostic = "[private-key diagnostic omitted]"
        raise RuntimeError(f"{shlex.join(map(str, args))} failed: exit {result.returncode}, expected {expected}: {diagnostic}")
    return result


class Lab:
    def __init__(self, image):
        self.prefix = "dutkit-topology-" + uuid.uuid4().hex
        self.image = image
        self.containers = {}
        self.network = None

    def exec(self, role, args, *, user="root", **kwargs):
        interactive = ["--interactive"] if kwargs.get("data") is not None else []
        return command(["docker", "exec", *interactive, "--user", user, self.containers[role], *args], **kwargs)

    def copy(self, role, path, destination):
        command(["docker", "cp", str(path), self.containers[role] + ":" + destination])

    def start(self):
        name = self.prefix + "-lan"
        command(["docker", "network", "create", "--internal", "--label", LABEL, name])
        self.network = name
        print("NETWORK " + name, flush=True)
        for role in ("workstation", "compute", "gateway"):
            name = self.prefix + "-" + role
            command(create_command(name, self.image, self.network))
            self.containers[role] = name
            print("CONTAINER " + name, flush=True)
            command(["docker", "network", "disconnect", self.network, name])
            command(["docker", "network", "connect", "--alias", role, self.network, name])
            command(["docker", "start", name])

    def close(self):
        errors = []
        for name in reversed(list(self.containers.values())):
            result = command(["docker", "rm", "--force", owned_name(name)], expected=None)
            if result.returncode:
                errors.append(name)
        if self.network:
            result = command(["docker", "network", "rm", owned_name(self.network)], expected=None)
            if result.returncode:
                errors.append(self.network)
        if errors:
            raise RuntimeError("cleanup failed for exact owned resources: " + ", ".join(errors))


def private(path, data):
    path.write_bytes(data if isinstance(data, bytes) else data.encode())
    path.chmod(0o600)


def generate_key(path):
    command(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)])


def sshd_config(machine=False):
    text = """Port 22
ListenAddress 0.0.0.0
HostKey /fixture/host
PidFile /fixture/sshd.pid
AuthorizedKeysFile /fixture/authorized_keys
StrictModes yes
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
UsePAM no
LogLevel VERBOSE
AllowAgentForwarding no
X11Forwarding no
PermitTunnel no
PermitTTY no
AllowStreamLocalForwarding no
Subsystem sftp internal-sftp
"""
    if machine:
        return text + "AllowUsers machine\nMaxSessions 0\nAllowTcpForwarding local\nPermitOpen 127.0.0.1:8765\nPermitListen none\n"
    return text.replace("PermitTTY no", "PermitTTY yes") + "AllowUsers fixture\nAllowTcpForwarding no\n"


def provision_product(lab, owned, args, gateway="gateway", compute="compute"):
    for role, name, binary in ((compute, "dutkit", args.dutkit), (gateway, "dutkitd", args.dutkitd)):
        lab.copy(role, binary, "/usr/local/bin/" + name)
    payload = owned / "gateway"
    payload.mkdir(mode=0o700)
    private(payload / "lab.toml", (ROOT / "config/lab.example.toml").read_bytes())
    private(payload / "fixtures.json", json.dumps({"schema_version": 1, "devices": [
        {"device_id": "bench-" + name + "-01", "identity": "mock-" + name, "bytes": []}
        for name in ("uart", "probe", "usb")]}))
    raw = secrets.token_bytes(32)
    private(payload / "credentials.json", json.dumps({"schema_version": 1, "credentials": [{
        "credential_id": "topology-tester", "principal": "topology-tester", "role": "tester",
        "sha256": hashlib.sha256(raw).hexdigest()}]}))
    private(owned / "token", raw.hex())
    lab.copy(compute, owned / "token", "/fixture/token")
    lab.exec(compute, ["chown", "10001:10001", "/fixture/token"])
    lab.copy(gateway, payload, "/fixture/data")
    lab.exec(gateway, ["chown", "-R", "10001:10001", "/fixture/data"])
    lab.exec(gateway, ["mkdir", "-m", "700", "/fixture/data/runtime"], user="10001:10001")
    for host in sorted({compute, gateway}):
        lab.copy(host, HERE / "peer.py", "/fixture/peer.py")
        lab.exec(host, ["chmod", "644", "/fixture/peer.py"])
    lab.exec(gateway, ["python3", "/fixture/peer.py", "daemon"], user="10001:10001")


def provision(lab, owned, args):
    for name in ("engineer", "machine", "compute-host", "gateway-host", "wrong-host"):
        generate_key(owned / name)
    known = "".join(host + " " + (owned / (host + "-host.pub")).read_text()
                    for host in ("compute", "gateway"))
    private(owned / "known_hosts", known)
    private(owned / "wrong_known_hosts", "gateway " + (owned / "wrong-host.pub").read_text())
    for role, key in (("compute", "engineer"), ("gateway", "machine")):
        lab.copy(role, owned / (role + "-host"), "/fixture/host")
        lab.copy(role, owned / (key + ".pub"), "/fixture/authorized_keys")
        private(owned / "sshd_config", sshd_config(role == "gateway"))
        lab.copy(role, owned / "sshd_config", "/fixture/sshd_config")
        # docker cp can preserve the source UID on this engine. SSH StrictModes
        # requires the key file's owner to be root or the authenticated user.
        lab.exec(role, ["chown", "0:0", "/fixture/host", "/fixture/authorized_keys", "/fixture/sshd_config"])
        lab.exec(role, ["chmod", "600", "/fixture/host", "/fixture/authorized_keys"])
        # Product protected-file traversal opens ancestors O_RDONLY|DIRECTORY:
        # root-owned ancestors must be readable, not merely searchable.
        lab.exec(role, ["chmod", "755", "/fixture"])
        # Parent directory and authorized_keys are root-owned and not writable by users.
        lab.exec(role, ["chmod", "644", "/fixture/authorized_keys"])
        lab.exec(role, ["/usr/sbin/sshd", "-t", "-f", "/fixture/sshd_config"])
        lab.exec(role, ["/usr/sbin/sshd", "-f", "/fixture/sshd_config", "-E", "/fixture/sshd.log"])
        lab.exec(role, ["chmod", "600", "/fixture/sshd.log"])
    for role, key in (("workstation", "engineer"), ("compute", "machine")):
        lab.copy(role, owned / key, "/fixture/" + ("fixture" if key == "engineer" else key))
        lab.copy(role, owned / "known_hosts", "/fixture/known_hosts")
        lab.exec(role, ["chmod", "755", "/fixture"])
        lab.exec(role, ["chmod", "644", "/fixture/known_hosts"])
        lab.exec(role, ["chown", "10001:10001", "/fixture/" + ("fixture" if key == "engineer" else key)])
    lab.copy("compute", owned / "wrong_known_hosts", "/fixture/wrong_known_hosts")
    lab.exec("compute", ["chmod", "644", "/fixture/wrong_known_hosts"])
    provision_product(lab, owned, args)


def accept_diagnostics(cli):
    connected = cli("connect")
    data = connected.get("data", {})
    if (connected.get("ok") is not True or data.get("mcp_compatible") is not True
            or not isinstance(data.get("tool_count"), int) or data["tool_count"] < 11
            or data.get("profile_written") is not False or data.get("hardware_verified") is not False
            or data.get("health", {}).get("backend") != "mock"):
        raise RuntimeError("actual connect did not verify MCP without profile/hardware side effects")
    status = cli("status")
    data = status.get("data", {})
    devices = data.get("devices", [])
    if (status.get("ok") is not True or data.get("backend") != "mock"
            or data.get("hardware_verified") is not False or data.get("atomic_snapshot") is not False
            or data.get("transport_service_verified") is not False
            or sorted(item.get("device_id", "") for item in devices) != ["bench-probe-01", "bench-uart-01", "bench-usb-01"]
            or any(item.get("leased") is not False for item in devices)):
        raise RuntimeError("actual status is missing authorized inventory or overclaims operational health")


def accept(lab):
    # -f exits only after successful SSH auth and local bind; no startup retries.
    forward = ssh("machine", "gateway")
    tunnel = forward[:-1] + ["-M", "-S", "/home/fixture/transport", "-f", "-N", "-L", "127.0.0.1:18765:127.0.0.1:8765", forward[-1]]
    lab.exec("compute", tunnel, user="10001:10001")
    engineer = ssh("fixture", "compute")
    def cli(*args, expected=0):
        cmd = ["dutkit", "--endpoint", "http://127.0.0.1:18765", "--token-file", "/fixture/token", "--output", "json", "--timeout", "5", *args]
        value = json.loads(lab.exec("workstation", engineer + [shlex.join(cmd)], user="root", expected=expected).stdout)
        if expected == 0 and value.get("ok") is not True:
            raise RuntimeError("CLI did not return successful domain envelope")
        return value
    print("CASE actual workstation SSH → compute CLI → forwarding → gateway", flush=True)
    cli("health")
    cli("devices", "list")
    accept_diagnostics(cli)
    lease = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
    cli("lease", "release", lease)
    lab.exec("workstation", engineer + ["python3 /fixture/peer.py protocol"], user="root")
    print("CASE forwarding-only machine session/destination negatives", flush=True)
    for denied, args in enumerate(([], ["true"], ["-s", "sftp"], ["-tt", "true"]), 1):
        cmd = forward if not args else forward[:-1] + list(args[:-1]) + [forward[-1], args[-1]]
        result = lab.exec("compute", cmd, user="10001:10001", expected=None)
        if result.returncode == 0:
            raise RuntimeError("machine session unexpectedly accepted")
        # OpenSSH 10 reports MaxSessions=0 as a generic channel-open failure,
        # not necessarily SSH_OPEN_ADMINISTRATIVELY_PROHIBITED. Prove the exact
        # server-side policy reason, rather than accepting any nonzero exit.
        lab.exec("gateway", ["python3", "-c", "from pathlib import Path; "
                 f"assert Path('/fixture/sshd.log').read_text().count('no more sessions') == {denied}"])
    # direct-tcpip opens request destinations and fails immediately on PermitOpen.
    for destination in ("127.0.0.1:22", "example.invalid:53", "gateway:8765"):
        result = lab.exec("compute", forward[:-1] + ["-W", destination, forward[-1]], user="10001:10001", expected=None)
        if result.returncode == 0 or b"administratively prohibited" not in result.stderr:
            raise RuntimeError("unrelated forwarding was not administratively denied")
    wrong = ssh("machine", "gateway", known="/fixture/wrong_known_hosts")
    result = lab.exec("compute", wrong + ["true"], user="10001:10001", expected=None)
    if result.returncode == 0 or b"Host key verification failed" not in result.stderr:
        raise RuntimeError("wrong host key did not fail closed")
    result = lab.exec("compute", forward[:-1] + ["-f", "-N", "-L", "127.0.0.1:18765:127.0.0.1:8765", forward[-1]], user="10001:10001", expected=None)
    if result.returncode == 0 or b"cannot listen to port" not in result.stderr:
        raise RuntimeError("conflicting local port did not fail closed")
    result = lab.exec("compute", forward[:-1] + ["-f", "-N", "-R", "127.0.0.1:28765:127.0.0.1:8765", forward[-1]], user="10001:10001", expected=None)
    if result.returncode == 0 or b"remote port forwarding failed" not in result.stderr:
        raise RuntimeError("unauthorized reverse listener did not fail closed")
    for role, port in (("gateway", 8765), ("compute", 18765)):
        result = lab.exec(role, ["ss", "-H", "-ltn"]).stdout.decode()
        matches = [line for line in result.splitlines() if f":{port} " in line]
        if len(matches) != 1 or f"127.0.0.1:{port} " not in matches[0]:
            raise RuntimeError("product or forward listener is not loopback-only")
    print("CASE independent engineer reconnect and explicit transport recovery", flush=True)
    lab.exec("workstation", engineer + ["tmux new-session -d -s dutkit-fixture 'sleep 300'"], user="root")
    lab.exec("workstation", engineer + ["tmux has-session -t dutkit-fixture"], user="root")
    lease = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
    lab.exec("compute", forward[:-1] + ["-S", "/home/fixture/transport", "-O", "exit", forward[-1]], user="10001:10001")
    failed = lab.exec("workstation", engineer + ["dutkit --endpoint http://127.0.0.1:18765 --token-file /fixture/token --timeout 2 --output json health"], user="root", expected=None)
    if failed.returncode == 0:
        raise RuntimeError("CLI succeeded with hardware transport disconnected")
    lab.exec("workstation", engineer + ["tmux has-session -t dutkit-fixture"], user="root")
    lab.exec("compute", tunnel, user="10001:10001")
    busy = cli("lease", "acquire", "bench-probe-01", expected=4)
    if busy.get("error", {}).get("code") != "BUSY":
        raise RuntimeError("transport loss freed an existing group lease")
    cli("lease", "release", lease)


def main():
    import matrix
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkit", type=Path, required=True)
    parser.add_argument("--dutkitd", type=Path, required=True)
    parser.add_argument("--base-image", required=True, type=base_image)
    parser.add_argument("--scenario", choices=("lan", "nat", "coloc", "all"), default="all")
    parser.add_argument("--image", help="reuse an owned immutable sha256 image ID after label/base verification")
    parser.add_argument("--clients", action="store_true", help="also run actual OpenCode/Codex inside each compute host using local deterministic inference")
    parser.add_argument("--opencode", type=Path, help="explicit OpenCode ELF executable; otherwise PATH lookup when --clients")
    parser.add_argument("--codex", type=Path, help="explicit Codex ELF executable; otherwise PATH lookup when --clients")
    args = parser.parse_args()
    args.dutkit = args.dutkit.resolve(strict=True)
    args.dutkitd = args.dutkitd.resolve(strict=True)
    executables = ["dutkit", "dutkitd"]
    if args.clients:
        for name in ("opencode", "codex"):
            candidate = getattr(args, name) or shutil.which(name)
            if not candidate:
                raise ValueError("--clients requires actual " + name + " executable")
            path = Path(candidate).resolve(strict=True)
            with path.open("rb") as stream:
                if stream.read(4) != b"\x7fELF":
                    raise ValueError("actual client must be an ELF executable, not a wrapper or home directory")
            setattr(args, name, path)
            executables.append(name)
    elif args.opencode or args.codex:
        raise ValueError("client executable options require --clients")
    old = os.umask(0o077)
    owned = Path(tempfile.mkdtemp(prefix="dutkit-topology-", dir="/tmp/opencode"))
    os.umask(old)
    # Freeze artifacts before later concurrent Cargo builds replace target files.
    for name in executables:
        destination = owned / name
        shutil.copyfile(getattr(args, name), destination)
        destination.chmod(0o755)
        setattr(args, name, destination)
    image = args.image or "dutkit-topology:" + uuid.uuid4().hex
    report = {"status": "incomplete", "base": args.base_image, "image": image,
              "binaries": {name: hashlib.sha256(getattr(args, name).read_bytes()).hexdigest() for name in executables},
              "matrix": {name: "not-run" for name in matrix.scenarios("all")}, "cases": {}}
    def terminate(_signal, _frame):
        raise RuntimeError("topology runner terminated")
    signal.signal(signal.SIGTERM, terminate)
    print("OWNED " + str(owned), flush=True)
    try:
        if args.image:
            if not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
                raise ValueError("--image requires an immutable sha256 ID, not a mutable tag")
            inspection = json.loads(command(["docker", "image", "inspect", image]).stdout)[0]
            base = json.loads(command(["docker", "image", "inspect", args.base_image]).stdout)[0]
            layers = base["RootFS"]["Layers"]
            if inspection["Config"].get("Labels", {}).get("org.dutkit.test") != "topology" or inspection["RootFS"]["Layers"][:len(layers)] != layers:
                raise ValueError("--image must be topology-labelled and descended from the pinned Debian base")
        else:
            command(["docker", "build", "--pull=false", "--tag", image, "--label", LABEL,
                     "--build-arg", "BASE_IMAGE=" + args.base_image, "-"], data=build_context(HERE), timeout=600)
        print("IMAGE retained " + image, flush=True)
        report["image_id"] = command(["docker", "image", "inspect", "--format", "{{.Id}}", image]).stdout.decode().strip()
        blocked_nat = None
        for scenario in matrix.scenarios(args.scenario):
            if blocked_nat and scenario.startswith("NAT-"):
                report["matrix"][scenario] = "blocked-by-environment"
                report["cases"][scenario] = {"error": blocked_nat}
                continue
            case_dir = owned / scenario
            case_dir.mkdir(mode=0o700)
            lab = Lab(image) if scenario == "LAN-01" else matrix.MatrixLab(image, scenario)
            case = {"status": "incomplete"}
            report["cases"][scenario] = case
            try:
                lab.start()
                role = "gateway" if scenario == "LAN-01" else lab.roles["gateway"]
                versions = lab.exec(role, ["dpkg-query", "-W", "openssh-server", "openssh-client", "python3", "iproute2", "nftables", "socat", "tmux"]).stdout.decode()
                case["packages"] = versions
                print(versions, end="", flush=True)
                if scenario == "LAN-01":
                    provision(lab, case_dir, args)
                    accept(lab)
                else:
                    matrix.provision(lab, case_dir, args)
                    matrix.accept(lab, case_dir)
                    case["topology"] = lab.details
                if args.clients:
                    import client_acceptance
                    compute = "compute" if scenario == "LAN-01" else lab.roles["compute"]
                    port = 18765 if scenario == "LAN-01" or lab.roles["gateway"] != compute else 8765
                    case["actual_clients"] = client_acceptance.accept(lab, case_dir, args, compute, port)
                case["status"] = "pass"
                report["matrix"][scenario] = "bounded-pass"
            except Exception as error:
                case["status"] = "fail"
                case["error"] = str(error)
                report["matrix"][scenario] = "fail"
                print("CASE FAIL " + scenario + ": " + str(error), flush=True)
                if scenario.startswith("NAT-") and "Operation not permitted" in str(error):
                    blocked_nat = str(error)
                for host in lab.containers:
                    if host.startswith("router-"):
                        continue
                    for child in ("data/daemon.log", "sshd.log"):
                        destination = case_dir / (host + "-" + child.replace("/", "-"))
                        command(["docker", "cp", lab.containers[host] + ":/fixture/" + child, str(destination)], expected=None)
                        if destination.exists():
                            destination.chmod(0o600)
            finally:
                case["resources"] = {"containers": list(lab.containers.values()),
                                     "networks": lab.networks if hasattr(lab, "networks") else [lab.network]}
                try:
                    lab.close()
                    case["cleanup"] = "pass"
                except Exception as error:
                    case["cleanup"] = "fail"
                    case["cleanup_error"] = str(error)
                    report["matrix"][scenario] = "fail"
                for name in ("engineer", "machine", "compute-host", "gateway-host", "wrong-host", "token", "gateway/credentials.json",
                             "engineer-key", "gateway-key", "compute-key", "jump-key", "bastion-host"):
                    path = case_dir / name
                    if path.is_file():
                        path.unlink()
        if any(report["matrix"][scenario] != "bounded-pass" for scenario in matrix.scenarios(args.scenario)):
            raise RuntimeError("one or more requested scenarios failed; inspect report.json")
        report["status"] = "pass-bounded-" + args.scenario
    except Exception as error:
        report["status"] = "fail"
        report["error"] = str(error)
        raise
    finally:
        private(owned / "report.json", json.dumps(report, indent=2) + "\n")
        print("REPORT " + str(owned / "report.json"), flush=True)
    print("PASS bounded product transport scenarios: " + args.scenario)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit("FAIL topology: " + str(error)) from None
