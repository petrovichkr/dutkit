"""Explicit NAT/co-location fixtures; not product lifecycle configuration."""
import json
import ipaddress
from pathlib import Path
import shlex

import run


PLACEMENTS = {
    "NAT-01": {"gateway": "gateway", "workstation": "gateway", "compute": "compute", "bastion": "bastion"},
    "NAT-02": {"gateway": "gateway", "workstation": "compute", "compute": "compute", "bastion": "bastion"},
    "NAT-03": {"gateway": "gateway", "workstation": "workstation", "compute": "compute", "bastion": "bastion"},
    "COLOC-01": {"gateway": "compute", "compute": "compute", "workstation": "workstation", "bastion": "bastion"},
    "COLOC-02": {"gateway": "compute", "compute": "compute", "workstation": "compute"},
    "COLOC-03": {"gateway": "bastion", "bastion": "bastion", "compute": "compute", "workstation": "workstation"},
}


def scenarios(group):
    if group == "lan":
        return ["LAN-01"]
    if group == "all":
        return ["LAN-01", *PLACEMENTS]
    if group in ("nat", "coloc"):
        return [name for name in PLACEMENTS if name.lower().startswith(group)]
    raise ValueError("unknown scenario group")


def net_admin_allowed(host, nat):
    return nat and (host.startswith("router-") or host in ("gateway", "compute", "workstation"))


def router_rules(private_if, public_if, private_cidr, bastion_ip):
    return f'''table inet dutkit_filter {{
 chain input {{ type filter hook input priority filter; policy drop;
  ct state established,related accept
 }}
 chain forward {{ type filter hook forward priority filter; policy drop;
  ct state established,related accept
  iifname "{private_if}" oifname "{public_if}" ip saddr {private_cidr} ip daddr {bastion_ip} tcp dport 22 counter accept comment "dutkit-outbound-ssh"
  ip daddr {private_cidr} ct state new counter drop comment "dutkit-deny-ingress"
 }}
}}
table ip dutkit_nat {{
 chain postrouting {{ type nat hook postrouting priority srcnat; policy accept;
  oifname "{public_if}" ip saddr {private_cidr} counter masquerade comment "dutkit-masquerade"
 }}
}}
'''


def bastion_config(api_port):
    common = run.sshd_config().split("AllowUsers fixture\n")[0]
    return common.replace("PermitTTY yes", "PermitTTY no").replace("AuthorizedKeysFile /fixture/authorized_keys", "AuthorizedKeysFile /fixture/authorized_%u") + f'''GatewayPorts no
AllowUsers gatewaylink computelink jump
MaxSessions 0
AllowTcpForwarding no
PermitOpen none
PermitListen none
Match User gatewaylink
 AllowTcpForwarding remote
 PermitListen 127.0.0.1:28765
Match User computelink
 AllowTcpForwarding yes
 PermitOpen 127.0.0.1:{api_port}
 PermitListen 127.0.0.1:2222
Match User jump
 AllowTcpForwarding local
 PermitOpen 127.0.0.1:2222
'''


class MatrixLab(run.Lab):
    def __init__(self, image, scenario):
        super().__init__(image)
        self.scenario = scenario
        self.roles = PLACEMENTS[scenario]
        self.nat = scenario.startswith("NAT-")
        self.networks = []
        self.addresses = {}
        self.routers = {}
        self.details = {"placement": self.roles, "network_kind": "independent-nat" if self.nat else "co-location-not-nat"}

    def network_create(self, suffix, subnet=None):
        name = self.prefix + "-" + suffix
        args = ["docker", "network", "create", "--internal", "--label", run.LABEL]
        if subnet:
            args += ["--subnet", subnet]
        run.command([*args, name])
        self.networks.append(name)
        print("NETWORK " + name, flush=True)
        return name

    def container_create(self, host, network, ip=None):
        args = run.create_command(self.prefix + "-" + host, self.image, network)
        if network.startswith("container:"):
            index = args.index("--hostname")
            del args[index:index + 2]
        if net_admin_allowed(host, self.nat):
            args[-1:-1] = ["--cap-add=NET_ADMIN"]
        if host.startswith("router-") and host != "router-public":
            args[-1:-1] = ["--sysctl", "net.ipv4.ip_forward=1"]
        if ip:
            args[-1:-1] = ["--ip", ip]
        run.command(args)
        self.containers[host] = self.prefix + "-" + host
        print("CONTAINER " + self.containers[host], flush=True)
        run.command(["docker", "start", self.containers[host]])
        self.exec(host, ["chmod", "755", "/fixture"])

    def start(self):
        hosts = sorted(set(self.roles.values()))
        if not self.nat:
            network = self.network_create("lan") if "bastion" in hosts else "none"
            for host in hosts:
                self.container_create(host, network)
                if network != "none":
                    self.addresses[host] = run.command(["docker", "inspect", "--format", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", self.containers[host]]).stdout.decode().strip()
            return
        # A unique /16 slice, not a shared-bridge NAT imitation. Docker rejects
        # a collision; this runner never retries by silently changing topology.
        octet = 128 + int(self.prefix.split("-")[2][:2], 16) % 120
        public = f"10.{octet}.0"
        network = self.network_create("public", public + ".0/24")
        self.container_create("router-public", network, public + ".10")
        # Bastion has no NET_ADMIN. Its public namespace's owned router installs
        # test routes so ingress denial cannot be attributed to missing routes.
        self.container_create("bastion", "container:" + self.containers["router-public"])
        self.addresses["bastion"] = public + ".10"
        for index, host in enumerate(sorted(set(hosts) - {"bastion"}), 1):
            private = f"10.{octet}.{index}"
            private_network = self.network_create("private-" + host, private + ".0/24")
            router = "router-" + host
            self.container_create(router, private_network, private + ".2")
            router_ip = public + "." + str(20 + index)
            run.command(["docker", "network", "connect", "--ip", router_ip, network, self.containers[router]])
            self.container_create(host, private_network, private + ".10")
            self.addresses[host] = private + ".10"
            self.exec(host, ["ip", "route", "replace", "default", "via", private + ".2"])
            interfaces = json.loads(self.exec(router, ["ip", "-j", "addr"]).stdout)
            by_ip = {address["local"]: interface["ifname"] for interface in interfaces for address in interface.get("addr_info", [])}
            rules = router_rules(by_ip[private + ".2"], by_ip[router_ip], private + ".0/24", self.addresses["bastion"])
            self.exec(router, ["nft", "-f", "-"], data=rules.encode())
            self.exec("router-public", ["ip", "route", "add", private + ".0/24", "via", router_ip])
            self.routers[host] = {"container": router, "public_ip": router_ip, "private_cidr": private + ".0/24"}
        self.details["routers"] = self.routers

    def counters(self, host):
        ruleset = json.loads(self.exec(self.routers[host]["container"], ["nft", "-j", "list", "ruleset"]).stdout)
        return {entry["rule"]["comment"]: next(expression["counter"]["packets"] for expression in entry["rule"]["expr"] if "counter" in expression)
                for entry in ruleset["nftables"] if "rule" in entry and "comment" in entry["rule"]}

    def prove_nat(self):
        if not self.nat:
            return
        # Compute's real sshd listener is reachable locally; outside requests
        # have a correct route through its NAT router but must be dropped.
        self.exec(self.roles["compute"], ["python3", "-c", "import socket; s=socket.create_connection(('127.0.0.1',22),2); s.close()"])
        for host, router in self.routers.items():
            before = self.counters(host)
            if before["dutkit-masquerade"] < 1:
                raise RuntimeError("SSH did not traverse active NAT masquerading")
            for port in (22, 8765):
                code = ("import socket; s=socket.socket(); s.settimeout(1); "
                        f"r=s.connect_ex(({self.addresses[host]!r},{port})); s.close(); assert r != 0")
                self.exec("bastion", ["python3", "-c", code])
            after = self.counters(host)
            if after["dutkit-deny-ingress"] <= before["dutkit-deny-ingress"]:
                raise RuntimeError("outside ingress was not dropped by the owned router")
            # The SSH server must observe the router's public source address,
            # not the private host's address: independent proof of translation.
            self.exec("bastion", ["python3", "-c", "from pathlib import Path; "
                      f"assert 'Connection from {router['public_ip']} ' in Path('/fixture/sshd.log').read_text()"])
            router["counters_after_ingress"] = after

    def close(self):
        errors = []
        for name in reversed(list(self.containers.values())):
            if run.command(["docker", "rm", "--force", run.owned_name(name)], expected=None).returncode:
                errors.append(name)
        for name in reversed(self.networks):
            if run.command(["docker", "network", "rm", run.owned_name(name)], expected=None).returncode:
                errors.append(name)
        if errors:
            raise RuntimeError("cleanup failed for exact owned resources: " + ", ".join(errors))


def install_file(lab, owned, host, name, data, *, owner="0:0", mode="600"):
    path = owned / (host + "-" + name)
    run.private(path, data)
    lab.copy(host, path, "/fixture/" + name)
    lab.exec(host, ["chown", owner, "/fixture/" + name])
    lab.exec(host, ["chmod", mode, "/fixture/" + name])


def start_sshd(lab, owned, host, key, config, authorized):
    lab.copy(host, owned / key, "/fixture/host")
    lab.exec(host, ["chown", "0:0", "/fixture/host"])
    lab.exec(host, ["chmod", "600", "/fixture/host"])
    for user, public in authorized.items():
        install_file(lab, owned, host, "authorized_" + user, public, mode="644")
    install_file(lab, owned, host, "sshd_config", config)
    lab.exec(host, ["/usr/sbin/sshd", "-t", "-f", "/fixture/sshd_config"])
    lab.exec(host, ["/usr/sbin/sshd", "-f", "/fixture/sshd_config", "-E", "/fixture/sshd.log"])
    lab.exec(host, ["chmod", "600", "/fixture/sshd.log"])


def routed_ssh(user, ip, key, alias):
    args = run.ssh(user, ip, key="/fixture/" + key)
    return args[:-1] + ["-o", "HostKeyAlias=" + alias, args[-1]]


def provision(lab, owned, args):
    roles = lab.roles
    keys = ("engineer-key", "gateway-key", "compute-key", "jump-key", "bastion-host", "compute-host", "wrong-host")
    for key in keys:
        run.generate_key(owned / key)
    known = "".join(alias + " " + (owned / (alias + "-host.pub")).read_text() for alias in ("bastion", "compute"))
    for host in sorted(set(roles.values())):
        install_file(lab, owned, host, "known_hosts", known, mode="644")
    compute, gateway, workstation = (roles[name] for name in ("compute", "gateway", "workstation"))
    for host, key in ((compute, "compute-key"), (gateway, "gateway-key"), (workstation, "jump-key"), (workstation, "engineer-key")):
        lab.copy(host, owned / key, "/fixture/" + key)
        lab.exec(host, ["chown", "10001:10001", "/fixture/" + key])
    if "bastion" in roles:
        bastion = roles["bastion"]
        for index, user in enumerate(("gatewaylink", "computelink", "jump"), 10003):
            lab.exec(bastion, ["useradd", "--uid", str(index), "--create-home", "--shell", "/bin/sh", user])
            lab.exec(bastion, ["passwd", "-d", user])
        start_sshd(lab, owned, bastion, "bastion-host", bastion_config(8765 if gateway == bastion else 28765), {
            user: (owned / (key + ".pub")).read_text() for user, key in
            (("gatewaylink", "gateway-key"), ("computelink", "compute-key"), ("jump", "jump-key"))})
        config = run.sshd_config().replace("AuthorizedKeysFile /fixture/authorized_keys", "AuthorizedKeysFile /fixture/authorized_%u")
        start_sshd(lab, owned, compute, "compute-host", config, {"fixture": (owned / "engineer-key.pub").read_text()})
    run.provision_product(lab, owned, args, gateway, compute)


def listener(lab, host, port, present=True):
    lines = lab.exec(host, ["ss", "-H", "-ltn"]).stdout.decode().splitlines()
    matches = [line for line in lines if f":{port} " in line]
    if (present and (len(matches) != 1 or f"127.0.0.1:{port} " not in matches[0])) or (not present and matches):
        raise RuntimeError(f"incorrect loopback listener state for {host}:{port}")


def accept(lab, owned):
    roles = lab.roles
    compute, gateway, workstation = (roles[name] for name in ("compute", "gateway", "workstation"))
    colocated = compute == gateway
    endpoint_port = 8765 if colocated else 18765
    bastion = roles.get("bastion")
    controls = {}
    if bastion:
        ip = lab.addresses[bastion]
        for user, host, key in (("gatewaylink", gateway, "gateway-key"), ("computelink", compute, "compute-key"), ("jump", workstation, "jump-key")):
            controls[user] = routed_ssh(user, ip, key, "bastion")
        if gateway not in (compute, bastion):
            base = controls["gatewaylink"]
            controls["gateway-tunnel"] = base[:-1] + ["-M", "-S", "/home/fixture/gateway-control", "-f", "-N", "-R", "127.0.0.1:28765:127.0.0.1:8765", base[-1]]
            lab.exec(gateway, controls["gateway-tunnel"], user="10001:10001")
        base = controls["computelink"]
        tunnel = base[:-1] + ["-M", "-S", "/home/fixture/compute-control", "-f", "-N", "-R", "127.0.0.1:2222:127.0.0.1:22"]
        if not colocated:
            tunnel += ["-L", "127.0.0.1:18765:127.0.0.1:" + str(8765 if gateway == bastion else 28765)]
        tunnel += [base[-1]]
        controls["compute-tunnel"] = tunnel
        lab.exec(compute, tunnel, user="10001:10001")
        jump = controls["jump"]
        proxy = jump[:-1] + ["-W", "127.0.0.1:2222", jump[-1]]
        engineer = routed_ssh("fixture", "compute", "engineer-key", "compute")
        engineer = engineer[:-1] + ["-o", "ProxyCommand=" + shlex.join(proxy), engineer[-1]]
    else:
        engineer = []

    def on_compute(command, expected=0):
        if workstation == compute:
            return lab.exec(compute, command, user="10001:10001", expected=expected)
        return lab.exec(workstation, engineer + [shlex.join(command)], user="10001:10001", expected=expected)

    def cli(*arguments, expected=0):
        result = on_compute(["dutkit", "--endpoint", f"http://127.0.0.1:{endpoint_port}", "--token-file", "/fixture/token",
                             "--output", "json", "--timeout", "3", *arguments], expected)
        value = json.loads(result.stdout)
        if expected == 0 and value.get("ok") is not True:
            raise RuntimeError("CLI did not return product success envelope")
        return value

    print("CASE " + lab.scenario + " actual CLI/MCP and explicit placements", flush=True)
    cli("health")
    cli("devices", "list")
    run.accept_diagnostics(cli)
    on_compute(["python3", "/fixture/peer.py", "protocol", str(endpoint_port)])
    lease = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
    if cli("lease", "acquire", "bench-probe-01", expected=4).get("error", {}).get("code") != "BUSY":
        raise RuntimeError("group lease policy did not survive the route")
    cli("lease", "release", lease)
    listener(lab, gateway, 8765)
    for host in sorted(set(roles.values())):
        processes = lab.exec(host, ["pgrep", "-x", "dutkitd"], expected=None)
        count = len(processes.stdout.splitlines())
        if count != (1 if host == gateway else 0):
            raise RuntimeError("placement created a duplicate or missing gateway owner")
    if bastion:
        listener(lab, bastion, 2222)
        listener(lab, bastion, 28765, "gateway-tunnel" in controls)
        for line in lab.exec(bastion, ["ss", "-H", "-ltn"]).stdout.decode().splitlines():
            address, port = line.split()[3].rsplit(":", 1)
            if not ipaddress.ip_address(address.strip("[]")).is_loopback and port != "22":
                raise RuntimeError("bastion exposes a non-SSH service on the public fixture bridge")
    listener(lab, compute, 18765, not colocated)
    lab.prove_nat()
    if not bastion:
        # No SSH transport is manufactured between roles on the same host.
        return

    print("CASE " + lab.scenario + " forwarding-only profiles and host-key/port failures", flush=True)
    denied = 0
    active = [("computelink", compute), ("jump", workstation)]
    if "gateway-tunnel" in controls:
        active.insert(0, ("gatewaylink", gateway))
    for user, host in active:
        base = controls[user]
        for suffix in ([], ["true"], ["-s", "sftp"], ["-tt", "true"]):
            cmd = base if not suffix else base[:-1] + suffix[:-1] + [base[-1], suffix[-1]]
            if lab.exec(host, cmd, user="10001:10001", expected=None).returncode == 0:
                raise RuntimeError("bastion machine credential accepted a session")
            denied += 1
            lab.exec(bastion, ["python3", "-c", "from pathlib import Path; "
                     f"assert Path('/fixture/sshd.log').read_text().count('no more sessions') == {denied}"])
        result = lab.exec(host, base[:-1] + ["-W", "example.invalid:53", base[-1]], user="10001:10001", expected=None)
        if result.returncode == 0 or b"administratively prohibited" not in result.stderr:
            raise RuntimeError("bastion allowed unrelated DNS forwarding")
        result = lab.exec(host, base[:-1] + ["-N", "-f", "-R", "127.0.0.1:29999:127.0.0.1:22", base[-1]], user="10001:10001", expected=None)
        if result.returncode == 0 or b"remote port forwarding failed" not in result.stderr:
            raise RuntimeError("bastion accepted an unapproved remote listener")
    base = controls["computelink"]
    wrong = "bastion " + (owned / "wrong-host.pub").read_text()
    install_file(lab, owned, compute, "wrong_known_hosts", wrong, mode="644")
    bad = base[:-1] + ["-o", "UserKnownHostsFile=/fixture/wrong_known_hosts", base[-1], "true"]
    # OpenSSH uses the first occurrence of an option, so replace, not append.
    bad[bad.index("UserKnownHostsFile=/fixture/known_hosts")] = "UserKnownHostsFile=/fixture/wrong_known_hosts"
    result = lab.exec(compute, bad, user="10001:10001", expected=None)
    if result.returncode == 0 or b"Host key verification failed" not in result.stderr:
        raise RuntimeError("bastion host-key mismatch did not fail closed")
    conflict = base[:-1] + ["-f", "-N", "-R", "127.0.0.1:2222:127.0.0.1:22", base[-1]]
    result = lab.exec(compute, conflict, user="10001:10001", expected=None)
    if result.returncode == 0 or b"remote port forwarding failed" not in result.stderr:
        raise RuntimeError("reverse listener conflict did not fail closed")
    if not colocated:
        conflict = base[:-1] + ["-f", "-N", "-L", "127.0.0.1:18765:127.0.0.1:28765", base[-1]]
        result = lab.exec(compute, conflict, user="10001:10001", expected=None)
        if result.returncode == 0 or b"cannot listen to port" not in result.stderr:
            raise RuntimeError("local API forwarding port conflict did not fail closed")
    if workstation != compute:
        install_file(lab, owned, workstation, "wrong_compute_known_hosts", "compute " + (owned / "wrong-host.pub").read_text(), mode="644")
        bad = list(engineer)
        bad[bad.index("UserKnownHostsFile=/fixture/known_hosts")] = "UserKnownHostsFile=/fixture/wrong_compute_known_hosts"
        result = lab.exec(workstation, bad + ["true"], user="10001:10001", expected=None)
        if result.returncode == 0 or b"Host key verification failed" not in result.stderr:
            raise RuntimeError("final compute host-key mismatch did not fail closed")

    print("CASE " + lab.scenario + " engineer reconnect and explicit independent recovery", flush=True)
    on_compute(["tmux", "new-session", "-d", "-s", "dutkit-fixture", "sleep 300"])
    on_compute(["tmux", "has-session", "-t", "dutkit-fixture"])
    if workstation != compute:
        lab.exec(workstation, engineer[:-1] + ["-tt", engineer[-1], "test -t 0"], user="10001:10001")
    lease = cli("lease", "acquire", "bench-uart-01")["data"]["lease_id"]
    if "gateway-tunnel" in controls:
        base = controls["gatewaylink"]
        lab.exec(gateway, base[:-1] + ["-S", "/home/fixture/gateway-control", "-O", "exit", base[-1]], user="10001:10001")
        failed = on_compute(["dutkit", "--endpoint", f"http://127.0.0.1:{endpoint_port}", "--token-file", "/fixture/token", "--timeout", "2", "health"], expected=None)
        if failed.returncode == 0:
            raise RuntimeError("API succeeded after its gateway tunnel was removed")
        on_compute(["tmux", "has-session", "-t", "dutkit-fixture"])
        lab.exec(gateway, controls["gateway-tunnel"], user="10001:10001")
    if cli("lease", "acquire", "bench-probe-01", expected=4).get("error", {}).get("code") != "BUSY":
        raise RuntimeError("disconnect freed an existing lease")
    cli("lease", "release", lease)
    # Drop compute's outbound reverse SSH session, never its daemon/tmux. The
    # gateway's independently initiated listener remains intact when present.
    base = controls["computelink"]
    lab.exec(compute, base[:-1] + ["-S", "/home/fixture/compute-control", "-O", "exit", base[-1]], user="10001:10001")
    if "gateway-tunnel" in controls:
        listener(lab, bastion, 28765)
    lab.exec(compute, controls["compute-tunnel"], user="10001:10001")
    on_compute(["tmux", "has-session", "-t", "dutkit-fixture"])
    cli("health")
