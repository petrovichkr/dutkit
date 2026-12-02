#!/usr/bin/env python3
"""Statically verify actual CLI-generated SSH/systemd in one isolated container."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile

import run


MACHINE_POLICY = {
    "authenticationmethods": "publickey", "passwordauthentication": "no",
    "kbdinteractiveauthentication": "no", "maxsessions": "0",
    "forcecommand": "/usr/bin/false", "permittty": "no",
    "allowagentforwarding": "no", "x11forwarding": "no",
    "permittunnel": "no", "allowstreamlocalforwarding": "no", "gatewayports": "no",
}
ENGINEER_POLICY = {
    "authenticationmethods": "any", "passwordauthentication": "no",
    "kbdinteractiveauthentication": "no", "maxsessions": "10", "forcecommand": "none",
    "permittty": "yes", "allowagentforwarding": "yes", "x11forwarding": "yes",
    "permittunnel": "no", "allowstreamlocalforwarding": "yes", "gatewayports": "no",
    "allowtcpforwarding": "no", "permitopen": "none", "permitlisten": "none",
}


def fixtures():
    """Independent input/oracle, deliberately not derived from product restrictions."""
    def host(name, roles):
        return {"id": name, "roles": roles, "ssh_address": name + ".example.test",
                "ssh_port": 22, "user": "fixture", "uid": 10001}

    def access(name, source, target, user):
        return {"id": name, "initiator": source, "target": target, "user": user,
                "key_file": "/home/fixture/.ssh/" + name,
                "known_hosts_file": "/home/fixture/.ssh/known_hosts"}

    def render(hosts, accesses, route):
        text = "schema_version = 1\n"
        if not accesses:
            text += "ssh_access = []\n"
        for section, rows in (("hosts", hosts), ("ssh_access", accesses), ("routes", [route])):
            for row in rows:
                text += "\n[[" + section + "]]\n"
                text += "".join(key + " = " + json.dumps(value) + "\n" for key, value in row.items())
        return text

    def policy(direction, opens=(), listens=()):
        return {"direction": direction, "open": list(opens), "listen": list(listens)}

    hosts = [host(name, [name]) for name in ("gateway", "compute", "workstation")]
    engineer = access("engineer-compute", "workstation", "compute", "engineer")
    route = {"id": "lab", "mode": "lan", "gateway": "gateway", "compute": "compute",
             "workstation": "workstation", "mcp_port": 9411, "agent_port": 19411,
             "machine_access": "compute-gateway", "engineer_access": "engineer-compute"}
    lan = {"toml": render(hosts, [access("compute-gateway", "compute", "gateway", "machine"), engineer], route),
           "hosts": {"gateway": {"machine": policy("local", ["127.0.0.1:9411"])},
                     "compute": {}, "workstation": {}}}
    nat_route = {**route, "mode": "nat", "mcp_port": 9413, "agent_port": 19413,
                 "bastion": "bastion", "bastion_mcp_port": 29413, "bastion_ssh_port": 2413,
                 "machine_access": "compute-bastion", "gateway_access": "gateway-bastion",
                 "jump_access": "workstation-bastion"}
    nat = {"toml": render(hosts + [host("bastion", ["bastion"])], [
        access("gateway-bastion", "gateway", "bastion", "gateway_forward"),
        access("compute-bastion", "compute", "bastion", "compute_forward"),
        access("workstation-bastion", "workstation", "bastion", "workstation_forward"), engineer], nat_route),
        "hosts": {"gateway": {}, "compute": {}, "workstation": {}, "bastion": {
            "gateway_forward": policy("remote", listens=["127.0.0.1:29413"]),
            "compute_forward": policy("yes", ["127.0.0.1:29413"], ["127.0.0.1:2413"]),
            "workstation_forward": policy("local", ["127.0.0.1:2413"])}}}
    colocated = {"toml": render([host("all", ["gateway", "compute", "workstation", "bastion"])], [], {
        "id": "local", "mode": "lan", "gateway": "all", "compute": "all", "workstation": "all",
        "mcp_port": 9417, "agent_port": 19417}), "hosts": {"all": {}}}
    return {"lan": lan, "nat": nat, "colocated": colocated}


def verify_image(image, base_image):
    base_image = run.base_image(base_image)
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
        raise ValueError("--image requires an immutable sha256 ID")
    inspection = json.loads(run.command(["docker", "image", "inspect", image]).stdout)[0]
    base = json.loads(run.command(["docker", "image", "inspect", base_image]).stdout)[0]
    layers = base["RootFS"]["Layers"]
    if (inspection["Id"] != image or not layers
            or inspection["Config"].get("Labels", {}).get("org.dutkit.test") != "topology"
            or inspection["RootFS"]["Layers"][:len(layers)] != layers):
        raise ValueError("image must be exact, topology-labelled and descended from pinned Debian base")
    return inspection["Id"]


class ParserLab(run.Lab):
    def start(self):
        name = self.prefix + "-gateway"
        arguments = run.create_command(name, self.image, "none")
        arguments.insert(-1, "--cap-drop=ALL")
        run.command(arguments)
        self.containers["gateway"] = name
        run.command(["docker", "start", name])


def plan_data(raw):
    value = json.loads(raw)
    if not isinstance(value, dict) or value.get("ok") is not True or not isinstance(value.get("data"), dict):
        raise ValueError("setup did not return a successful domain envelope")
    return value["data"]


def sshd_files(plan):
    return selected_files(plan, "sshd", "conf")


def systemd_files(plan):
    return selected_files(plan, "systemd", "service")


def selected_files(plan, directory, extension):
    result = []
    seen = set()
    files = plan.get("files")
    if not isinstance(files, list) or len(files) > 64:
        raise ValueError("missing or excessive generated files")
    for item in files:
        path = item["path"]
        if not path.startswith(directory + "/"):
            continue
        if (not re.fullmatch(directory + r"/dutkit-[a-z0-9_-]+\." + extension, path) or path in seen
                or not isinstance(item["contents"], str) or len(item["contents"].encode()) > 65536):
            raise ValueError("unsafe, duplicate or excessive generated " + directory + " file")
        seen.add(path)
        result.append(item)
    return result


def projection(raw):
    selected = set(MACHINE_POLICY) | set(ENGINEER_POLICY)
    result = {}
    for line in raw.decode().splitlines():
        key, *values = line.split()
        if key not in selected:
            continue
        if key in result:
            raise ValueError("duplicate effective policy field: " + key)
        result[key] = values
    return result


def assert_policy(effective, expected):
    for key, values in expected.items():
        if effective.get(key) != values:
            raise RuntimeError(f"effective {key}: {effective.get(key)!r}, expected {values!r}")


def assert_machine(effective, expected):
    policy = {key: value.split() for key, value in MACHINE_POLICY.items()}
    policy.update(allowtcpforwarding=[expected["direction"]], permitopen=expected["open"] or ["none"],
                  permitlisten=expected["listen"] or ["none"])
    assert_policy(effective, policy)


def assert_engineer(effective):
    assert_policy(effective, {key: value.split() for key, value in ENGINEER_POLICY.items()})


def config(directory, include):
    # Global-only directives precede Include: Match all resets conditions, not
    # the parser's global context. Defaults below Include are Match-compatible.
    return ("Port 22222\nListenAddress 127.0.0.1\nHostKey /fixture/parser-host\n"
            "PidFile /fixture/parser.pid\nUsePAM no\nSubsystem sftp internal-sftp\n"
            + (f"Include {directory}/sshd/*.conf\n" if include else "")
            + "".join(key + " " + value + "\n" for key, value in ENGINEER_POLICY.items()))


def stream_files(lab, remote, payload):
    # Create files as container root without relying on docker cp ownership.
    lab.exec("gateway", ["python3", "-c",
             "import json,os,sys; from pathlib import Path; os.umask(0o077); "
             "root=Path(sys.argv[1]); root.mkdir(mode=0o700); "
             "[( (root/name).parent.mkdir(mode=0o700,parents=True,exist_ok=True), "
             "(root/name).write_text(text)) for name,text in json.load(sys.stdin).items()]", remote],
             data=json.dumps(payload).encode())


def verify_units(lab, remote, units):
    result = {"status": "not-applicable" if not units else "pass", "count": len(units), "units": {}}
    for unit in units:
        # verify builds an in-process test manager, not a connection to PID 1.
        # systemd 257 rejects --offline=yes here (it is security-only).
        checked = lab.exec("gateway", ["systemd-analyze", "--generators=no", "--man=no", "--no-pager",
                                      "verify", remote + "/" + unit["path"]], expected=None, timeout=30)
        diagnostic = (checked.stdout + checked.stderr).decode(errors="replace")
        diagnostic = diagnostic.replace(remote, "[fixture]")
        diagnostic = re.sub(r"(?i)Bearer\s+\S+", "Bearer [REDACTED]", diagnostic)
        diagnostic = re.sub(r"[0-9a-fA-F]{64}", "[REDACTED]", diagnostic)
        if "PRIVATE KEY" in diagnostic:
            diagnostic = "[private-key diagnostic omitted]"
        result["units"][unit["path"]] = {"exit": checked.returncode, "diagnostic": diagnostic[:4096],
                                         "sha256": hashlib.sha256(unit["contents"].encode()).hexdigest()}
        if checked.returncode != 0:
            result["status"] = "fail"
    return result


def invalid_unit_control(lab):
    unit = {"path": "systemd/dutkit-negative-control.service",
            "contents": "[Service]\nType=simple\nExecStart=/fixture/dutkit-intentionally-absent\n"}
    remote = "/fixture/unit-negative-control"
    stream_files(lab, remote, {unit["path"]: unit["contents"]})
    result = verify_units(lab, remote, [unit])
    detail = result["units"][unit["path"]]
    if (result["status"] != "fail" or "dutkit-intentionally-absent" not in detail["diagnostic"]
            or "not executable" not in detail["diagnostic"]):
        raise RuntimeError("systemd verifier did not specifically reject missing ExecStart executable")
    return {"status": "pass-rejected-missing-executable", "verification": result}


def accept_host(lab, owned, name, plan, expected):
    selected = sshd_files(plan)
    units = systemd_files(plan)
    if len(selected) != len(expected):
        raise RuntimeError("generated sshd file count disagrees with independent fixture")
    if name == "colocated-all" and units:
        raise RuntimeError("fully co-located plan generated a redundant SSH unit")
    local = owned / name
    local.mkdir(mode=0o700)
    (local / "sshd").mkdir(mode=0o700)
    for item in selected + units:
        (local / item["path"]).parent.mkdir(mode=0o700, exist_ok=True)
        run.private(local / item["path"], item["contents"])
    remote = "/fixture/" + name
    run.private(local / "sshd_config", config(remote, bool(selected)))
    # docker cp may preserve the host UID. With all capabilities dropped, root
    # cannot bypass that private owner's mode. Stream only our explicit files
    # and create them as the container user instead; no mounts or host keys.
    payload = {"sshd_config": (local / "sshd_config").read_text()}
    payload.update({item["path"]: item["contents"] for item in selected + units})
    stream_files(lab, remote, payload)
    args = ["/usr/sbin/sshd", "-f", remote + "/sshd_config"]
    lab.exec("gateway", args + ["-t"])
    effective = {}
    for user in [*expected, "engineer"]:
        raw = lab.exec("gateway", args + ["-T", "-C", f"user={user},host=fixture.example.test,addr=127.0.0.1"]).stdout
        value = projection(raw)
        if user == "engineer":
            assert_engineer(value)
        else:
            assert_machine(value, expected[user])
        effective[user] = value
    systemd = verify_units(lab, remote, units)
    return {"status": "fail" if systemd["status"] == "fail" else "pass", "sshd_syntax": "pass", "effective": effective,
            "generated_sha256": {item["path"]: hashlib.sha256(item["contents"].encode()).hexdigest()
                                 for item in selected},
            "systemd": systemd}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkit", type=Path, required=True)
    parser.add_argument("--image", required=True)
    parser.add_argument("--base-image", type=run.base_image, required=True)
    args = parser.parse_args()
    args.dutkit = args.dutkit.resolve(strict=True)
    old = os.umask(0o077)
    try:
        owned = Path(tempfile.mkdtemp(prefix="dutkit-generated-", dir="/tmp/opencode"))
    finally:
        os.umask(old)
    binary = owned / "dutkit"
    shutil.copyfile(args.dutkit, binary)
    binary.chmod(0o700)
    report = {"status": "incomplete", "base": args.base_image, "image": args.image,
              "dutkit_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(), "cases": {},
              "scope": "generated sshd effective policy and static systemd unit verification; no SSH connections or service execution"}
    lab = ParserLab(args.image)
    def terminate(_signal, _frame):
        raise RuntimeError("generated parser acceptance terminated or exceeded 15 minutes")
    previous = {sig: signal.signal(sig, terminate) for sig in (signal.SIGTERM, signal.SIGALRM)}
    signal.alarm(900)
    print("OWNED " + str(owned), flush=True)
    try:
        verify_image(args.image, args.base_image)
        lab.start()
        report["packages"] = lab.exec("gateway", ["dpkg-query", "-W", "openssh-server", "openssh-client"]).stdout.decode()
        report["dutkit_version"] = run.command([str(binary), "--version"]).stdout.decode().strip()
        # Host key never leaves this disposable container or enters any report.
        lab.exec("gateway", ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "/fixture/parser-host"])
        report["systemd_version"] = lab.exec("gateway", ["systemd-analyze", "--version"]).stdout.decode()[:4096]
        help_text = lab.exec("gateway", ["systemd-analyze", "--help"]).stdout.decode()
        for flag in ("--generators", "--man", "--no-pager"):
            if flag not in help_text:
                raise RuntimeError("systemd-analyze lacks required bounded static-verification option: " + flag)
        counts = {"lan-compute": 1, "nat-gateway": 1, "nat-compute": 1}
        report["systemd"] = {"status": "incomplete", "expected_units": sum(counts.values()), "verified_units": 0}
        report["systemd"]["mode"] = "static verify with generators disabled; --offline is security-only in systemd 257"
        for scenario, fixture in fixtures().items():
            topology = owned / (scenario + ".toml")
            run.private(topology, fixture["toml"])
            for host, expected in fixture["hosts"].items():
                name = scenario + "-" + host
                report["cases"][name] = {"status": "incomplete"}
                raw = run.command([str(binary), "--output", "json", "setup", "--topology", str(topology),
                                   "--host", host, "--plan"]).stdout
                plan = plan_data(raw)
                if len(systemd_files(plan)) != counts.get(name, 0):
                    raise RuntimeError("generated service count disagrees with independent fixture: " + name)
                report["cases"][name] = accept_host(lab, owned, name, plan, expected)
                if report["cases"][name]["status"] != "pass":
                    raise RuntimeError("generated systemd unit rejected: " + name + "; inspect case diagnostics")
                report["systemd"]["verified_units"] += report["cases"][name]["systemd"]["count"]
                print("PASS " + name, flush=True)
        report["systemd_negative_control"] = invalid_unit_control(lab)
        report["systemd"]["status"] = "pass-static-verification"
        report["status"] = "pass-bounded-generated-templates-static"
    except Exception as error:
        report["status"] = "fail"
        report["error"] = str(error)
        raise
    finally:
        try:
            lab.close()
            report["cleanup"] = "pass"
        except Exception as error:
            report["status"] = "fail"
            report["cleanup"] = "fail"
            report["cleanup_error"] = str(error)
            raise
        finally:
            signal.alarm(0)
            for sig, handler in previous.items():
                signal.signal(sig, handler)
            run.private(owned / "report.json", json.dumps(report, indent=2) + "\n")
            print("REPORT " + str(owned / "report.json"), flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit("FAIL generated templates: " + str(error)) from None
