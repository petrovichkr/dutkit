#!/usr/bin/env python3
"""Demonstrate release and TTL handoff with the product and GNU Screen on Linux."""

import argparse
from contextlib import contextmanager, ExitStack
import errno
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import select
import shlex
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import termios
import time
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "clients"))
from run import ready, stop, write_private


STAND = "uart-stand"
UART = "demo-uart"
GREETING = b"mock-uart-ready"
WAIT = 4
TTL = 15


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def trace(message):
    print(message, flush=True)


class Demo:
    def __init__(self, dutkit, dutkitd, screen, root):
        self.dutkit = dutkit
        self.dutkitd = dutkitd
        self.screen = screen
        self.root = root
        self.env = {"PATH": "/usr/bin:/bin", "HOME": str(root), "LANG": "C.UTF-8",
                    "TERM": "xterm", "NO_COLOR": "1", "SCREENDIR": str(root / "screen"),
                    "SYSSCREENRC": str(root / "empty-screenrc")}
        (root / "screen").mkdir()
        (root / "runtime").mkdir()
        write_private(root / "empty-screenrc", "")
        write_private(root / "screenrc", "logfile flush 1\n")

    @contextmanager
    def child(self, command, stderr=subprocess.DEVNULL):
        trace("$ " + shlex.join(map(str, command)))
        with subprocess.Popen(command, env=self.env, cwd=self.root, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=stderr, start_new_session=True,
                              bufsize=0) as process:
            try:
                yield process
            finally:
                if process.poll() is None:
                    stop(process)

    def run(self, command, expected=0, log=True):
        if log:
            trace("$ " + shlex.join(map(str, command)))
        result = subprocess.run(command, env=self.env, cwd=self.root, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=WAIT, check=False)
        if expected is not None:
            require(result.returncode == expected,
                    f"{Path(command[0]).name}: exit {result.returncode}, expected {expected}")
        return result

    def token(self, who):
        return self.root / f"{who}.token"

    def start(self, stack):
        config = self.root / "lab.toml"
        fixture = self.root / "fixture.json"
        store = self.root / "credentials.json"
        write_private(config, Path(__file__).with_name("lab.toml").read_text())
        write_private(fixture, json.dumps({"schema_version": 1, "devices": [
            {"device_id": UART, "identity": "demo-virtual-uart", "bytes": []}]}))
        self.run([self.dutkit, "config", "validate", "--file", config])
        self.run([self.dutkitd, "credentials", "init", "--store", store])
        for who in ("alice", "bob"):
            self.run([self.dutkitd, "credentials", "issue", "--store", store,
                      "--credential-id", f"{who}-key", "--principal", who,
                      "--role", "tester", "--token-file", self.token(who)])
        self.daemon = stack.enter_context(self.child(
            [self.dutkitd, "serve", "--config", config, "--credentials", store,
             "--mock-fixtures", fixture, "--runtime-dir", self.root / "runtime",
             "--listen-port", "0"], stderr=subprocess.PIPE))
        self.endpoint = ready(self.daemon, time.monotonic() + 8).removesuffix("/mcp")
        require(self.cli("health")["backend"] == "mock", "expected mock backend")

    def cli_args(self, who):
        return [self.dutkit, "--endpoint", self.endpoint, "--token-file", self.token(who),
                "--timeout", "2"]

    def cli(self, *args, expected_error=None):
        result = self.run([*self.cli_args("alice"), "--output", "json", *args],
                          expected=2 if expected_error else 0)
        envelope = json.loads(result.stdout)
        if expected_error:
            require(envelope.get("ok") is False and envelope["error"]["code"] == expected_error,
                    f"Alice CLI {' '.join(args)}: expected {expected_error}")
            return None
        require(envelope.get("ok") is True, f"Alice CLI {' '.join(args)}: expected success")
        return envelope["data"]

    def attach_args(self, who, lease):
        return [*self.cli_args(who), "uart", "attach", UART, "--lease", lease]

    def reject_attach(self, who, lease, exit_code, code):
        result = self.run(self.attach_args(who, lease), expected=exit_code)
        require(not result.stdout and result.stderr.startswith(f'dutkit: "{code}": '.encode())
                and len(result.stderr.splitlines()) == 1, f"{who} attach: expected {code}")
        trace(f"{who} attach: {code}")


class Mcp:
    """Bob's real Streamable HTTP session; only standard MCP requests."""

    def __init__(self, demo):
        self.port = urlsplit(demo.endpoint).port
        self.token = demo.token("bob").read_text().strip()
        self.session = None
        self.version = "2025-03-26"
        self.request_id = 0
        result = self.request("initialize", {
            "protocolVersion": self.version, "capabilities": {},
            "clientInfo": {"name": "dutkit-stand-demo", "version": "1"},
        })
        require(self.session and result["serverInfo"]["name"] == "dutkitd",
                "Bob MCP: expected a dutkitd session")
        self.version = result["protocolVersion"]
        self.request("notifications/initialized", expected=202)

    def request(self, method, params=None, expected=200):
        trace("Bob MCP " + method + (" " + json.dumps(params) if params is not None else ""))
        message = {"jsonrpc": "2.0", "method": method}
        if expected == 200:
            self.request_id += 1
            message["id"] = self.request_id
        if params is not None:
            message["params"] = params
        headers = {"Accept": "application/json, text/event-stream", "Content-Type": "application/json",
                   "Authorization": "Bearer " + self.token}
        if self.session:
            headers.update({"Mcp-Session-Id": self.session, "MCP-Protocol-Version": self.version})
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=WAIT)
        try:
            connection.request("POST", "/mcp", json.dumps(message), headers)
            response = connection.getresponse()
            require(response.status == expected, f"MCP {method}: HTTP {response.status}, expected {expected}")
            self.session = response.getheader("Mcp-Session-Id") or self.session
            if expected == 202:
                return None
            body = response.read(65537)
            require(len(body) <= 65536, f"MCP {method}: response too large")
            if response.getheader("Content-Type", "").startswith("text/event-stream"):
                events = body.replace(b"\r\n", b"\n").split(b"\n\n")
                payloads = [b"\n".join(line[5:].lstrip(b" ") for line in event.splitlines()
                                       if line.startswith(b"data:")).strip() for event in events]
                messages = [json.loads(payload) for payload in payloads if payload]
                require(len(messages) == 1, f"MCP {method}: expected one SSE response")
                result = messages[0]
            else:
                result = json.loads(body)
            require(result.get("id") == self.request_id and "result" in result,
                    f"MCP {method}: missing matching JSON-RPC result")
            return result["result"]
        finally:
            connection.close()

    def tool(self, name, arguments, error=None):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        envelope = result["structuredContent"]
        if error is not None:
            require(result.get("isError") is True and envelope.get("ok") is False and
                    envelope["error"]["code"] == error, f"Bob {name}: expected {error}")
            trace(f"Bob MCP {name}: {error}")
            return None
        require(not result.get("isError") and envelope.get("ok") is True, f"Bob {name}: expected success")
        return envelope["data"]

    def acquire(self, error=None):
        return self.tool("lab_stand_acquire", {"stand_id": STAND, "ttl_seconds": 60}, error)


class Terminal:
    def __init__(self, demo, stack, case, who, lease):
        self.demo = demo
        self.lease = lease
        self.attach = stack.enter_context(demo.child(demo.attach_args(who, lease), stderr=subprocess.PIPE))
        require(select.select([self.attach.stderr], [], [], WAIT)[0], f"{who}: attach never announced a PTY")
        line = self.attach.stderr.readline(128).strip()
        require(re.fullmatch(rb"/dev/pts/[0-9]+", line), f"{who}: attach did not announce a PTY")
        self.path = Path(os.fsdecode(line))
        self.fd = os.open(self.path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK | os.O_NOFOLLOW)
        stack.callback(os.close, self.fd)
        info = os.fstat(self.fd)
        require(stat.S_ISCHR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600 and
                info.st_uid == os.geteuid(), f"{who}: unexpected PTY owner or mode")
        # A serial Screen can flush already queued bytes on open. Observe the
        # unsolicited greeting on the witness fd before launching Screen.
        greeting = b""
        deadline = time.monotonic() + WAIT
        while len(greeting) < len(GREETING) + 2:
            require(select.select([self.fd], [], [], max(0, deadline - time.monotonic()))[0],
                    f"{who}: no unsolicited virtual UART greeting")
            chunk = os.read(self.fd, 128)
            require(chunk, f"{who}: EOF before virtual UART greeting")
            greeting += chunk
        require(greeting == GREETING + b"\r\n", f"{who}: incorrect virtual UART greeting")
        trace(f"{who} attach PTY: received unsolicited {GREETING.decode()}")
        self.name = f"{case}-{who}-uart"
        self.capture = demo.root / f"{self.name}.log"
        self.screen = stack.enter_context(demo.child(
            [demo.screen, "-D", "-m", "-ln", "-c", demo.root / "screenrc", "-S", self.name,
             "-L", "-Logfile", self.capture, self.path, "115200"]))
        deadline = time.monotonic() + WAIT
        while self.command("-Q", "windows", expected=None, log=False).returncode:
            self.live()
            require(time.monotonic() < deadline, f"{self.name}: Screen did not open")
            time.sleep(0.03)

    def command(self, *args, expected=0, log=True):
        return self.demo.run([self.demo.screen, "-S", f"{self.screen.pid}.{self.name}", "-p", "0", *args],
                             expected=expected, log=log)

    def receive(self, marker):
        deadline = time.monotonic() + WAIT
        while time.monotonic() < deadline:
            try:
                contents = self.capture.read_bytes()
            except FileNotFoundError:
                contents = b""
            if marker in contents:
                return contents
            self.live()
            time.sleep(0.03)
        raise RuntimeError(f"{self.name}: serial output log did not contain {marker!r}")

    def exchange(self, label):
        # Screen logs serial output, not `stuff` keystrokes. Require the slave
        # line discipline to have its own possible local echo disabled as well.
        require(not termios.tcgetattr(self.fd)[3] & (termios.ECHO | termios.ECHONL),
                f"{self.name}: local PTY echo is on")
        marker = f"{label}-{secrets.token_hex(4)}"
        self.command("-X", "stuff", marker)
        contents = self.receive(marker.encode())
        trace(f"{self.name} Screen serial output: received loopback {marker}")
        return marker.encode(), contents

    def live(self):
        require(self.attach.poll() is None and self.screen.poll() is None,
                f"{self.name}: attach or Screen exited before revocation")

    def hung_up(self, deadline):
        exit_code = self.attach.wait(timeout=max(0, deadline - time.monotonic()))
        observed = time.monotonic()
        diagnostic = self.attach.stderr.read(1024)
        require(exit_code == 5 and b"UART stream closed unexpectedly; cause unknown" in diagnostic
                and f"stand lease get -- {self.lease}\n".encode() in diagnostic,
                f"{self.name}: attach did not report the closure and suggest looking up its lease")
        require(self.screen.wait(timeout=max(0, deadline - time.monotonic())) == 0,
                f"{self.name}: Screen did not exit on hangup")
        return observed

    def stale(self):
        try:
            os.write(self.fd, b"stale-alice-write\r")
        except OSError as error:
            require(error.errno == errno.EIO, f"old Alice fd: expected EIO, got {error.errno}")
        else:
            raise RuntimeError("old Alice fd still accepts new data")
        require(os.read(self.fd, 4096) == b"", "old Alice fd: expected EOF")
        trace("old Alice fd (kept open): write EIO, read EOF")


def run_case(demo, bob, case):
    trace(f"=== {case} ===")
    with ExitStack() as stack:
        seconds = TTL if case == "ttl" else 60
        earliest = time.monotonic() + seconds
        lease = demo.cli("stand", "lease", "acquire", STAND, "--ttl", str(seconds))
        latest = time.monotonic() + seconds
        require(lease["state"] == "active" and lease["stand_id"] == STAND, "Alice lease is not active")
        lease_a = lease["lease_id"]
        alice = Terminal(demo, stack, case, "alice", lease_a)
        marker_a, _ = alice.exchange(f"{case}-alice")
        demo.cli("lease", "acquire", UART, expected_error="INVALID_ARGUMENT")
        trace("Alice legacy group acquire: INVALID_ARGUMENT in TOML v2")
        bob.acquire(error="BUSY")
        demo.reject_attach("bob", lease_a, 3, "FORBIDDEN")
        if case == "ttl":
            # After the pre-deadline liveness check, wait only on the process.
            # No renew, release, request, signal or close can trigger the hangup.
            remaining = earliest - 1 - time.monotonic()
            require(remaining > 0, "pre-expiry checks consumed the TTL")
            time.sleep(remaining)
            alice.live()
            trace("Alice attach, Screen and witness fd open near TTL; waiting without control requests")
            observed = alice.hung_up(latest + WAIT)
            require(observed >= earliest, "attach hangup was observed before server TTL")
            state = "expired"
        else:
            alice.live()
            require(demo.cli("stand", "lease", "release", lease_a)["state"] == "released",
                    "release did not report confirmed completion")
            alice.hung_up(time.monotonic() + WAIT)
            state = "released"
        require(demo.daemon.poll() is None, "gateway exited instead of revoking the channel")
        trace(f"{case}: product closed Alice attach and Screen exited; no test-side disconnect")
        alice.stale()
        require(not alice.path.exists(), "old PTY path still exists before Bob opens his PTY")
        require(demo.cli("stand", "lease", "get", "--", lease_a)["state"] == state,
                f"Alice lease: expected final state {state}")
        demo.reject_attach("alice", lease_a, 4, "LEASE_EXPIRED")

        lease = bob.acquire()
        lease_b = lease["lease_id"]
        require(lease["state"] == "active" and lease["stand_id"] == STAND and lease_b != lease_a,
                "Bob did not obtain a new active lease on the same stand")
        terminal_b = Terminal(demo, stack, case, "bob", lease_b)
        _, contents = terminal_b.exchange(f"{case}-bob")
        require(marker_a not in contents, "Bob's Screen displays Alice's previous marker")
        alice.stale()
        demo.reject_attach("alice", lease_a, 4, "LEASE_EXPIRED")
        require(bob.tool("lab_stand_release", {"lease_id": lease_b})["state"] == "released",
                "Bob release did not report completion")
        terminal_b.hung_up(time.monotonic() + WAIT)
        trace(f"{case}: Bob exchanged fresh bytes while Alice remained revoked")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkit", type=Path, default=Path("target/debug/dutkit"))
    parser.add_argument("--dutkitd", type=Path, default=Path("target/debug/dutkitd"))
    args = parser.parse_args()
    require(sys.platform == "linux", "the product attach and this demo require Linux")
    screen = shutil.which("screen")
    require(screen is not None, "GNU Screen is required")
    os.umask(0o077)
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    with tempfile.TemporaryDirectory(prefix="dutkit-stand-demo-", dir=parent) as directory, ExitStack() as stack:
        demo = Demo(args.dutkit.resolve(strict=True), args.dutkitd.resolve(strict=True), screen, Path(directory))
        version = demo.run([screen, "--version"]).stdout.decode().strip()
        require(version.startswith("Screen version "), "expected GNU Screen")
        trace(version)
        demo.start(stack)
        bob = Mcp(demo)
        run_case(demo, bob, "release")
        run_case(demo, bob, "ttl")
    trace("PASS: product mock stand handoff by release and TTL")


def interrupt(*_):
    raise KeyboardInterrupt


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupt)
    try:
        main()
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError, http.client.HTTPException) as error:
        sys.exit(f"FAIL: {error}")
    except KeyboardInterrupt:
        sys.exit("FAIL: interrupted")
