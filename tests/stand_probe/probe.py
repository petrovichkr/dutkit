#!/usr/bin/env python3
"""Local, single-UART revocation probe using the mock gateway and GNU Screen."""

import argparse
from contextlib import contextmanager, ExitStack
import errno
import json
import os
from pathlib import Path
import pty
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import termios
import threading
import time
import tty

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "clients"))
from run import ready, stop, write_private


DEVICE = "bench-uart-01"
TTL = 15
WAIT = 3


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def trace(case, message):
    print(f"{case}: {message}", flush=True)


@contextmanager
def raw_pty():
    master, slave = pty.openpty()
    try:
        tty.setraw(slave)
        yield master, slave
    finally:
        os.close(slave)
        os.close(master)


@contextmanager
def child(command, env, root, stderr=subprocess.DEVNULL):
    with subprocess.Popen(command, env=env, cwd=root, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=stderr,
                          start_new_session=True) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                stop(process)


class MockControl:
    """Use only the shipped CLI and its actual bearer-authenticated HTTP calls."""

    def __init__(self, dutkit, dutkitd, env, root, stack):
        self.dutkit = dutkit
        self.env = env
        self.root = root
        store = root / "credentials.json"
        credentials = [dutkitd, "credentials"]
        self.invoke([*credentials, "init", "--store", store])
        for user in ("alice", "bob"):
            self.invoke([*credentials, "issue", "--store", store,
                         "--credential-id", f"{user}-key", "--principal", user,
                         "--role", "tester", "--token-file", self.token(user)])
        runtime = root / "runtime"
        runtime.mkdir()
        write_private(root / "lab.toml", f"""
schema_version = 1
[server]
bind = "127.0.0.1"
port = 8765
max_request_bytes = 65536
[[devices]]
id = "{DEVICE}"
kind = "uart"
physical_resource_group = "probe-board"
baudrate = 115200
permissions = ["read_logs"]
max_read_bytes = 8192
[devices.selector]
by_id = "/dev/serial/by-id/PROBE-PLACEHOLDER"
""")
        write_private(root / "fixture.json", json.dumps({
            "schema_version": 1,
            "devices": [{"device_id": DEVICE, "identity": "probe-mock", "bytes": []}],
        }))
        daemon = stack.enter_context(child(
            [dutkitd, "serve", "--config", root / "lab.toml", "--credentials", store,
             "--mock-fixtures", root / "fixture.json", "--runtime-dir", runtime,
             "--listen-port", "0"], env, root, subprocess.PIPE))
        self.endpoint = ready(daemon, time.monotonic() + 10).removesuffix("/mcp")

    def token(self, user):
        return self.root / f"{user}.token"

    def invoke(self, command, exits=(0,)):
        result = subprocess.run(command, env=self.env, cwd=self.root, capture_output=True,
                                timeout=5, check=False)
        require(result.returncode in exits,
                f"{Path(command[0]).name} {command[1]}: exit {result.returncode}, expected {exits}")
        return json.loads(result.stdout)

    def cli(self, token, *args, expected=0, code=None):
        exits = (0, 3, 4) if expected is None else (expected,)
        result = self.invoke([self.dutkit, *args, "--endpoint", self.endpoint, "--token-file",
                              token, "--output", "json", "--timeout", "2"], exits)
        if expected is not None:
            require(result["ok"] == (expected == 0), f"{args[0]}: unexpected CLI envelope")
        if code is not None:
            actual = result["error"]["code"]
            require(actual == code, f"{args[0]}: got {actual}, expected {code}")
        return result

    def acquire(self, token, seconds=60, expected=0, code=None):
        return self.cli(token, "lease", "acquire", DEVICE, "--ttl", str(seconds),
                        expected=expected, code=code)


class Bridge:
    """One local channel. Closing the terminal PTY master hangs up its slaves."""

    def __init__(self, control, uart):
        self.control = control
        self.uart = uart
        self.worker = None

    @contextmanager
    def open(self, token, lease, deadline):
        # A successful mock log read attests owner and lease validity in this fixture.
        result = self.control.cli(token, "uart", "logs", DEVICE, "--lease", lease, expected=None)
        if not result["ok"]:
            raise PermissionError(result["error"]["code"])
        require(self.worker is None, "previous bridge closure is unconfirmed")
        require(time.monotonic() < deadline, "channel deadline already passed")
        master, witness = pty.openpty()
        try:
            tty.setraw(witness)
            os.set_blocking(master, False)
            os.set_blocking(witness, False)
            # Drop bytes queued at the virtual instrument while nobody owned it.
            termios.tcflush(self.uart, termios.TCIOFLUSH)
        except BaseException:
            os.close(witness)
            os.close(master)
            raise
        self.cancel = threading.Event()
        self.reason = None
        self.worker = threading.Thread(target=self.forward, args=(master, deadline))
        try:
            self.worker.start()
        except BaseException:
            self.worker = None
            os.close(witness)
            os.close(master)
            raise
        try:
            yield witness
        finally:
            try:
                self.cancel.set()
                self.confirm_closed()
            finally:
                os.close(witness)

    def forward(self, master, deadline):
        peer = {master: self.uart, self.uart: master}
        try:
            while not self.cancel.is_set() and time.monotonic() < deadline:
                remaining = max(0, deadline - time.monotonic())
                readable, _, _ = select.select(list(peer), [], [], min(0.05, remaining))
                for source in readable:
                    if self.cancel.is_set() or time.monotonic() >= deadline:
                        break
                    data = os.read(source, 4096)
                    if not data or os.write(peer[source], data) != len(data):
                        raise RuntimeError("EOF or short write in the PTY bridge")
            self.reason = "release" if self.cancel.is_set() else "ttl"
        except (OSError, RuntimeError) as error:
            self.reason = error
        finally:
            os.close(master)

    def confirm_closed(self):
        if self.worker is not None:
            self.worker.join(timeout=WAIT)
            require(not self.worker.is_alive(), "bridge did not confirm closure")
            require(self.reason in ("release", "ttl"), f"unexpected bridge stop: {self.reason}")
            self.worker = None
        return self.reason


class Terminal:
    """A real GNU Screen serial window, driven through its normal commands."""

    def __init__(self, screen, env, root, stack, witness):
        self.screen = screen
        self.env = env
        self.capture = root / "screen.txt"
        self.process = stack.enter_context(child(
            [screen, "-D", "-m", "-ln", "-c", "/dev/null", "-S", "uart",
             os.ttyname(witness), "115200"], env, root))
        end = time.monotonic() + WAIT
        while self.command("-Q", "windows").returncode:
            require(self.process.poll() is None and time.monotonic() < end,
                    "GNU Screen did not open its serial window")
            time.sleep(0.02)

    def command(self, *args):
        return subprocess.run([self.screen, "-S", f"{self.process.pid}.uart", "-p", "0", *args],
                              env=self.env, capture_output=True, timeout=2, check=False)

    def send(self, marker):
        require(self.command("-X", "stuff", marker.decode("ascii")).returncode == 0,
                "GNU Screen did not accept serial input")

    def receive(self, marker):
        end = time.monotonic() + WAIT
        while time.monotonic() < end:
            self.capture.unlink(missing_ok=True)
            require(self.command("-X", "hardcopy", self.capture).returncode == 0,
                    "GNU Screen hardcopy failed")
            if self.capture.exists():
                contents = self.capture.read_bytes()
                if marker in contents:
                    return contents
            time.sleep(0.02)
        raise RuntimeError(f"serial window did not display {marker!r}")


def exchange(case, name, terminal, instrument):
    outgoing = f"{case}-{name}-TO-UART".encode()
    incoming = f"{case}-{name}-FROM-UART".encode()
    terminal.send(outgoing)
    observed = b""
    end = time.monotonic() + WAIT
    while len(observed) < len(outgoing):
        readable, _, _ = select.select([instrument], [], [], max(0, end - time.monotonic()))
        require(readable, f"virtual UART did not receive {outgoing!r}")
        observed += os.read(instrument, 4096)
    require(observed == outgoing, f"unexpected input at virtual UART: {observed!r}")
    frame = incoming + b"\r\n"
    require(os.write(instrument, frame) == len(frame), "short virtual UART write")
    contents = terminal.receive(incoming)
    trace(case, f"Screen sent {outgoing.decode()}; instrument sent {incoming.decode()}; both observed")
    return contents


def reject_open(bridge, token, lease, deadline, code):
    try:
        with bridge.open(token, lease, deadline):
            raise RuntimeError(f"open unexpectedly succeeded; expected {code}")
    except PermissionError as error:
        require(error.args == (code,), f"open rejected with {error}, expected {code}")


def check_old_write(witness, instrument):
    outgoing = b"OLD-A-TO-UART"
    try:
        os.write(witness, outgoing)
    except OSError as error:
        require(error.errno == errno.EIO, f"old PTY write: expected EIO, got {error.errno}")
    else:
        raise RuntimeError("old PTY accepted a new write")
    require(not select.select([instrument], [], [], 0.15)[0],
            "unexpected input at virtual UART after revocation")


def check_old_path(path):
    try:
        reopened = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    except FileNotFoundError:
        return
    os.close(reopened)
    raise RuntimeError("old PTY path reopened after hangup")


def run_case(case, control, screen, env, root):
    with raw_pty() as (instrument, uart), ExitStack() as stack:
        os.set_blocking(uart, False)
        bridge = Bridge(control, uart)
        alice, bob = control.token("alice"), control.token("bob")
        seconds = TTL if case == "ttl" else 60
        # A monotonic lower bound on daemon expiry: the daemon cannot grant
        # the lease before we send the request. This is a conservative test timer.
        deadline = time.monotonic() + seconds
        lease_a = control.acquire(alice, seconds)["data"]["lease_id"]
        latest_expiry = time.monotonic() + seconds
        old = stack.enter_context(bridge.open(alice, lease_a, deadline))
        old_path = os.ttyname(old)
        terminal_a = Terminal(screen, env, root, stack, old)
        exchange(case, "A", terminal_a, instrument)
        control.acquire(bob, expected=4, code="BUSY")
        reject_open(bridge, bob, lease_a, deadline, "FORBIDDEN")
        trace(case, "B acquire BUSY; B with A lease FORBIDDEN")
        if case == "ttl":
            remaining = deadline - time.monotonic()
            require(remaining > 1, "initial exchange used too much of the TTL")
            time.sleep(remaining - 1)
            require(terminal_a.process.poll() is None, "A terminal exited before TTL")
        else:
            require(terminal_a.process.poll() is None, "A terminal exited before release")
            bridge.cancel.set()
        require(bridge.confirm_closed() == case, "bridge closed for the wrong reason")
        # No signal to Screen; the serial hangup ends it.
        require(terminal_a.process.wait(timeout=WAIT) == 0, "Screen did not exit cleanly on hangup")
        trace(case, "bridge closed PTY master while A Screen was open; Screen exited on hangup")
        if case == "release":
            control.acquire(bob, expected=4, code="BUSY")
            control.cli(alice, "lease", "release", lease_a)
            trace(case, "B still BUSY after hangup, before product release; A released")
        gap = f"{case}-AFTER-REVOKE".encode()
        check_old_write(old, instrument)
        frame = gap + b"\r\n"
        require(os.write(instrument, frame) == len(frame), "short virtual UART write")
        require(os.read(old, 4096) == b"", "old PTY did not produce EOF")
        check_old_path(old_path)
        if case == "ttl":
            # The daemon granted before the acquire response. Wait until the upper
            # bound as well before checking its expiry, without renewing/releasing A.
            time.sleep(max(0, latest_expiry - time.monotonic()))
        reject_open(bridge, alice, lease_a, deadline, "LEASE_EXPIRED")
        trace(case, "old FD write EIO / no UART input; fresh UART output / old FD EOF;"
              " old path absent; A reopening with old bearer+lease: LEASE_EXPIRED")
        deadline_b = time.monotonic() + 60
        lease_b = control.acquire(bob)["data"]["lease_id"]
        with ExitStack() as successor:
            current = successor.enter_context(bridge.open(bob, lease_b, deadline_b))
            terminal_b = Terminal(screen, env, root, successor, current)
            contents = exchange(case, "B", terminal_b, instrument)
            require(gap not in contents, "bytes queued between leases reached B")
            check_old_write(old, instrument)
            require(os.read(old, 4096) == b"", "the old channel revived after B attached")
            check_old_path(old_path)
            reject_open(bridge, alice, lease_a, deadline, "LEASE_EXPIRED")
        control.cli(bob, "lease", "release", lease_b)
        trace(case, "B acquired and exchanged; old A stayed revoked")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dutkit", type=Path, default=Path("target/release/dutkit"))
    parser.add_argument("--dutkitd", type=Path, default=Path("target/release/dutkitd"))
    args = parser.parse_args()
    dutkit = args.dutkit.resolve(strict=True)
    dutkitd = args.dutkitd.resolve(strict=True)
    screen = shutil.which("screen")
    require(screen is not None, "GNU Screen is required")
    os.umask(0o077)
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    with tempfile.TemporaryDirectory(prefix="dutkit-stand-", dir=parent) as directory:
        root = Path(directory)
        sockets = root / "screen"
        sockets.mkdir()
        env = {"PATH": "/usr/bin:/bin", "HOME": directory, "LANG": "C.UTF-8",
               "TERM": "xterm", "NO_COLOR": "1", "SCREENDIR": str(sockets)}
        with ExitStack() as stack:
            control = MockControl(dutkit, dutkitd, env, root, stack)
            require(control.cli(control.token("alice"), "health")["data"]["backend"] == "mock",
                    "gateway is not using the mock backend")
            for case in ("release", "ttl"):
                run_case(case, control, screen, env, root)
    print("PASS: release and TTL; probe processes stopped and private runtime removed")


def interrupt(*_):
    raise KeyboardInterrupt


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupt)
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f"FAIL: {error}")
    except KeyboardInterrupt:
        sys.exit("FAIL: interrupted")
