#!/usr/bin/env python3
"""One release handoff among three Unix accounts inside multi_user.sh."""

from contextlib import contextmanager, ExitStack
import json
import os
from pathlib import Path
import pwd
import re
import select
import subprocess
import sys
import time

from demo import STAND, UART, ready, require, stop, trace, write_private


DUTKIT = "/opt/dutkit"
DUTKITD = "/opt/dutkitd"
SCREEN = "/usr/bin/screen"
WAIT = 8
LEASE = ("stand", "lease")
OPEN_PTY = os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK | os.O_NOFOLLOW


class Account:
    def __init__(self, name, uid):
        record = pwd.getpwnam(name)
        self.home = Path("/work") / name
        require((record.pw_uid, record.pw_gid, record.pw_dir) == (uid, uid, str(self.home)),
                f"unexpected passwd entry for {name}")
        self.name = name
        self.uid = uid
        self.home.mkdir(mode=0o700)
        self.proc_args = {
            "user": uid, "group": uid, "extra_groups": [], "umask": 0o077, "cwd": self.home.parent,
            "env": {"PATH": "/usr/bin:/bin", "HOME": str(self.home), "LANG": "C.UTF-8",
                    "TERM": "xterm", "SCREENDIR": str(self.home / "screen"),
                    "SYSSCREENRC": str(self.home / "empty-screenrc")},
        }

    @property
    def token(self):
        return self.home / "token"

    def hand_over_home(self):
        os.chown(self.home, self.uid, self.uid)
        self.run([sys.executable, "-c", """
import os, sys
from pathlib import Path
uid = int(sys.argv[1])
assert os.getresuid() == os.getresgid() == (uid, uid, uid)
assert os.getgroups() == []
status = dict(line.split(':', 1) for line in Path('/proc/self/status').read_text().splitlines())
assert int(status['CapEff'], 16) == int(status['CapPrm'], 16) == 0
assert int(status['NoNewPrivs']) == 1
""", str(self.uid)])
        trace(f"{self.name}: {self.uid}:{self.uid}, no supplementary groups/capabilities")

    @contextmanager
    def child(self, args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
              stderr=subprocess.PIPE):
        with subprocess.Popen(args, **self.proc_args, stdin=stdin, stdout=stdout, stderr=stderr,
                              start_new_session=True, bufsize=0) as process:
            try:
                yield process
            finally:
                if process.poll() is None:
                    stop(process)

    def run(self, args, expected=0, stdin=subprocess.DEVNULL):
        result = subprocess.run(args, **self.proc_args, stdin=stdin, capture_output=True,
                                timeout=WAIT, check=False)
        if expected is not None:
            require(result.returncode == expected,
                    f"{self.name}: {Path(args[0]).name} exit {result.returncode}, expected {expected}")
        return result

    def protected_open_denied(self, path, flags):
        self.run([sys.executable, "-c", """
import errno, os, sys
try:
    fd = os.open(sys.argv[1], int(sys.argv[2]))
except OSError as error:
    assert error.errno == errno.EACCES, error.errno
else:
    os.close(fd)
    raise SystemExit("unexpected successful open")
""", path, str(flags)])
        trace(f"{self.name}: open({path}) -> EACCES")

    def args(self, endpoint):
        return [DUTKIT, "--endpoint", endpoint, "--token-file", self.token, "--timeout", "2"]

    def cli(self, endpoint, *args, busy=False):
        result = self.run([*self.args(endpoint), "--output", "json", *args],
                          expected=4 if busy else 0)
        envelope = json.loads(result.stdout)
        if busy:
            require(envelope["ok"] is False and envelope["error"]["code"] == "BUSY",
                    f"{self.name}: expected BUSY")
            trace(f"{self.name}: {' '.join(args[:3])} -> BUSY")
            return None
        require(envelope["ok"] is True, f"{self.name}: expected CLI success")
        return envelope["data"]

    def attach(self, endpoint, lease):
        return [*self.args(endpoint), "uart", "attach", UART, "--lease", lease]

    def reject_attach(self, endpoint, lease, exit_code, code):
        result = self.run(self.attach(endpoint, lease), expected=exit_code)
        require(not result.stdout and result.stderr.startswith(f'dutkit: "{code}": '.encode()),
                f"{self.name}: expected attach {code}")
        trace(f"{self.name}: uart attach -> {code}")


def provision(gateway, alice, bob):
    store = gateway.home / "credentials.json"
    gateway.run([DUTKITD, "credentials", "init", "--store", store])
    for client in (alice, bob):
        issue = [DUTKITD, "credentials", "issue", "--store", store,
                 "--credential-id", f"{client.name}-key", "--principal", client.name,
                 "--role", "tester", "--token-file"]
        if client is alice:
            direct = gateway.run([*issue, client.token], expected=1)
            require(json.loads(direct.stderr)["message"] ==
                    "credential administration unavailable or unsafe",
                    "issuing directly into the other UID's 0700 directory should fail")
            trace("gateway: direct issue into Alice's private directory refused")
        staging = gateway.home / f"{client.name}.token"
        gateway.run([*issue, staging])
        # The gateway UID opens the source; the client UID exclusively creates
        # the 0600 destination. The bearer goes only through this private pipe.
        with gateway.child(["cat", staging], stdout=subprocess.PIPE) as source:
            client.run(["sh", "-euC", "-c", 'umask 077; cat > "$1"', "sh", client.token],
                       stdin=source.stdout)
            require(source.wait(timeout=WAIT) == 0, "could not read staged token")
        client.run([sys.executable, "-c", """
import os, stat, sys
info = os.lstat(sys.argv[1])
assert stat.S_ISREG(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600
assert info.st_uid == os.getuid() and info.st_nlink == 1 and info.st_size == 64
""", client.token])
        gateway.run(["rm", "--", staging])
        trace(f"{client.name}: issued private token (0600), staging removed")
    return store


class Terminal:
    def __init__(self, stack, account, endpoint, lease):
        self.account = account
        self.capture = account.home / "screen.log"
        self.attach = stack.enter_context(account.child(account.attach(endpoint, lease)))
        require(select.select([self.attach.stderr], [], [], WAIT)[0], "no PTY announcement")
        line = self.attach.stderr.readline(128).strip()
        require(re.fullmatch(rb"/dev/pts/[0-9]+", line), "invalid PTY announcement")
        self.path = os.fsdecode(line)
        # Screen takes an exclusive serial open. Only this same-UID witness
        # opens before Screen; retain the descriptor for echo and hangup checks.
        self.witness = stack.enter_context(account.child([sys.executable, "-u", "-c", """
import errno, os, stat, sys, termios
fd = os.open(sys.argv[1], int(sys.argv[2]))
try:
    info = os.fstat(fd)
    assert stat.S_ISCHR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600
    assert info.st_uid == os.getuid()
    print("open")
    assert sys.stdin.readline() == "echo\\n"
    assert not termios.tcgetattr(fd)[3] & (termios.ECHO | termios.ECHONL)
    print("echo off")
    assert sys.stdin.readline() == "hangup\\n"
    try:
        os.write(fd, b"stale-write")
    except OSError as error:
        assert error.errno == errno.EIO, error.errno
    else:
        raise RuntimeError("stale descriptor accepted data")
    assert os.read(fd, 4096) == b""
    print("EIO/EOF")
finally:
    os.close(fd)
""", self.path, str(OPEN_PTY)], stdin=subprocess.PIPE, stdout=subprocess.PIPE))
        self.witness_reply(b"open")
        self.screen = stack.enter_context(account.child([
            SCREEN, "-D", "-m", "-ln", "-c", account.home / "screenrc", "-S", "uart",
            "-L", "-Logfile", self.capture, self.path, "115200",
        ]))
        deadline = time.monotonic() + WAIT
        while self.control("-Q", "windows", expected=None).returncode:
            self.live()
            require(time.monotonic() < deadline, "Screen did not open")
            time.sleep(0.03)
        self.witness.stdin.write(b"echo\n")
        self.witness_reply(b"echo off")
        trace(f"{account.name}: opened own PTY {self.path} (0600), local echo off")

    def witness_reply(self, expected):
        require(select.select([self.witness.stdout], [], [], WAIT)[0], "PTY witness timed out")
        require(self.witness.stdout.readline(32).strip() == expected,
                f"{self.account.name}: PTY witness did not report {expected.decode()}")

    def control(self, *args, expected=0):
        return self.account.run([SCREEN, "-S", f"{self.screen.pid}.uart", "-p", "0", *args],
                                expected=expected)

    def live(self):
        require(self.attach.poll() is None and self.screen.poll() is None,
                f"{self.account.name}: attach or Screen exited prematurely")

    def exchange(self, marker, earlier=None):
        self.control("-X", "stuff", marker)
        deadline = time.monotonic() + WAIT
        while time.monotonic() < deadline:
            self.live()
            # Read the serial output as its owner, never as the other client.
            log = self.account.run(["cat", self.capture], expected=None)
            if log.returncode == 0 and marker.encode() in log.stdout:
                require(earlier is None or earlier.encode() not in log.stdout,
                        "Bob's Screen received Alice's marker")
                trace(f"{self.account.name}: Screen received own loopback marker")
                return
            time.sleep(0.03)
        raise RuntimeError(f"{self.account.name}: no serial loopback in Screen log")

    def released(self):
        require(self.attach.wait(timeout=WAIT) == 5
                and b"UART stream closed unexpectedly" in self.attach.stderr.read(1024)
                and self.screen.wait(timeout=WAIT) == 0,
                f"{self.account.name}: attach/Screen did not hang up after release")
        self.witness.stdin.write(b"hangup\n")
        self.witness_reply(b"EIO/EOF")
        require(self.witness.wait(timeout=WAIT) == 0, "PTY witness failed")
        trace(f"{self.account.name}: release closed attach and Screen without a test signal; old fd EIO/EOF")


def main():
    os.umask(0o077)
    alice = Account("alice", 10001)
    bob = Account("bob", 10002)
    gateway = Account("gateway", 10003)
    for client in (alice, bob):
        screen_dir = client.home / "screen"
        screen_dir.mkdir()
        os.chown(screen_dir, client.uid, client.uid)
        for name, value in (("empty-screenrc", ""), ("screenrc", "logfile flush 1\n")):
            path = client.home / name
            write_private(path, value)
            os.chown(path, client.uid, client.uid)
        client.hand_over_home()

    runtime = gateway.home / "runtime"
    runtime.mkdir()
    os.chown(runtime, gateway.uid, gateway.uid)
    config = gateway.home / "lab.toml"
    write_private(config, Path(__file__).with_name("lab.toml").read_text())
    os.chown(config, gateway.uid, gateway.uid)
    fixture = gateway.home / "fixture.json"
    write_private(fixture, json.dumps({"schema_version": 1, "devices": [
        {"device_id": UART, "identity": "demo-virtual-uart", "bytes": []},
    ]}))
    os.chown(fixture, gateway.uid, gateway.uid)
    gateway.hand_over_home()
    gateway.run([DUTKIT, "config", "validate", "--file", config])
    store = provision(gateway, alice, bob)

    with ExitStack() as stack:
        daemon = stack.enter_context(gateway.child([
            DUTKITD, "serve", "--config", config, "--credentials", store,
            "--mock-fixtures", fixture, "--runtime-dir", runtime, "--listen-port", "0",
        ]))
        endpoint = ready(daemon, time.monotonic() + WAIT).removesuffix("/mcp")
        for client in (alice, bob):
            require(client.cli(endpoint, "health")["backend"] == "mock", "expected mock backend")
            client.protected_open_denied(store, os.O_RDONLY | os.O_NOFOLLOW)
        bob.protected_open_denied(alice.token, os.O_RDONLY | os.O_NOFOLLOW)
        alice.protected_open_denied(bob.token, os.O_RDONLY | os.O_NOFOLLOW)

        lease_a = alice.cli(endpoint, *LEASE, "acquire", STAND, "--ttl", "60")
        require(lease_a["state"] == "active" and lease_a["stand_id"] == STAND, "Alice lease is not active")
        first = Terminal(stack, alice, endpoint, lease_a["lease_id"])
        first.exchange("alice-before-release")
        bob.protected_open_denied(first.path, OPEN_PTY)
        bob.cli(endpoint, *LEASE, "acquire", STAND, "--ttl", "60", busy=True)
        bob.reject_attach(endpoint, lease_a["lease_id"], 3, "FORBIDDEN")
        first.live()

        require(alice.cli(endpoint, *LEASE, "release", lease_a["lease_id"])["state"] == "released",
                "release did not report completion")
        first.released()
        require(not os.path.exists(first.path), "Alice's original PTY still exists")
        lease_b = bob.cli(endpoint, *LEASE, "acquire", STAND, "--ttl", "60")
        require(lease_b["state"] == "active" and lease_b["stand_id"] == STAND
                and lease_b["lease_id"] != lease_a["lease_id"], "Bob has no new lease on the same stand")
        second = Terminal(stack, bob, endpoint, lease_b["lease_id"])
        second.exchange("bob-after-release", earlier="alice-before-release")
        alice.protected_open_denied(second.path, OPEN_PTY)
        alice.reject_attach(endpoint, lease_a["lease_id"], 4, "LEASE_EXPIRED")
        require(bob.cli(endpoint, *LEASE, "release", lease_b["lease_id"])["state"] == "released",
                "Bob release did not report completion")
        second.released()
        require(daemon.poll() is None, "gateway exited during handoff")
    trace("PASS: mock stand handed over between distinct Unix UIDs")


if __name__ == "__main__":
    main()
