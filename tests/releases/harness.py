"""Bounded, explicit-input offline release acceptance helpers."""
import hashlib
import json
import os
from pathlib import Path
import selectors
import stat
import subprocess
import time

MAX_BINARY = 128 * 1024 * 1024
MAX_OUTPUT = 256 * 1024
NAMES = {"dutkit", "dutkitd", "manifest.toml", "manifest.ed25519"}


def fixed_path(root, name):
    if name not in NAMES:
        raise ValueError("unsupported fixture name")
    return root / name


def input_stat(path):
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1 or not 0 < metadata.st_size <= MAX_BINARY:
        raise ValueError("input must be a bounded single-link regular file")
    return metadata


def digest(path):
    result = hashlib.sha256()
    total = 0
    with path.open("rb") as stream:
        while chunk := stream.read(1024 * 1024):
            total += len(chunk)
            if total > MAX_BINARY:
                raise ValueError("input exceeds bound")
            result.update(chunk)
    return total, result.hexdigest()


def freeze(source, destination):
    before = input_stat(source)
    fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        opened = os.fstat(fd)
        if (opened.st_dev, opened.st_ino, opened.st_size, opened.st_nlink) != (before.st_dev, before.st_ino, before.st_size, 1):
            raise ValueError("input changed before freeze")
        with os.fdopen(fd, "rb", closefd=False) as src, destination.open("xb") as dst:
            total = 0
            while chunk := src.read(1024 * 1024):
                total += len(chunk)
                if total > MAX_BINARY:
                    raise ValueError("input exceeds bound")
                dst.write(chunk)
        after = os.fstat(fd)
        if (after.st_size, after.st_mtime_ns, after.st_ctime_ns) != (before.st_size, before.st_mtime_ns, before.st_ctime_ns):
            raise ValueError("input changed while freezing")
    finally:
        os.close(fd)
    destination.chmod(0o700)
    return digest(destination)


def message(raw):
    if len(raw) > 16 * 1024:
        raise ValueError("manifest exceeds bound")
    return b"DutKit release manifest v1\0" + raw


def raw_public_key(der):
    prefix = bytes.fromhex("302a300506032b6570032100")
    if len(der) != 44 or not der.startswith(prefix):
        raise ValueError("unexpected Ed25519 SPKI DER")
    return der[len(prefix):]


def manifest(arch, artifacts):
    if arch not in ("x86_64", "aarch64") or set(artifacts) != {"dutkit", "dutkitd"}:
        raise ValueError("unsupported candidate")
    text = ('schema_version = 1\nproduct = "dutkit"\nversion = "0.1.1"\n'
            f'target_os = "debian13"\ntarget_arch = "{arch}"\nruntime_schema = 3\n')
    for name in ("dutkit", "dutkitd"):
        size, sha = artifacts[name]
        text += f'\n[[artifacts]]\nname = "{name}"\nsize_bytes = {size}\nsha256 = "{sha}"\n'
    return text.encode()


def openssl_commands(root):
    p = lambda name: str(root / name)
    return {
        "version": ["/usr/bin/openssl", "version"],
        "generate": ["/usr/bin/openssl", "genpkey", "-algorithm", "ED25519", "-out", p("private.pem")],
        "public": ["/usr/bin/openssl", "pkey", "-in", p("private.pem"), "-pubout", "-outform", "DER", "-out", p("public.der")],
        "sign": ["/usr/bin/openssl", "pkeyutl", "-sign", "-rawin", "-inkey", p("private.pem"), "-in", p("message.bin"), "-out", p("bundle/manifest.ed25519")],
        "verify": ["/usr/bin/openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER", "-inkey", p("public.der"), "-in", p("message.bin"), "-sigfile", p("bundle/manifest.ed25519")],
    }


def bounded_process(argv, *, env, timeout):
    with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, env=env, cwd=env["HOME"],
                          start_new_session=True) as process:
        output = [bytearray(), bytearray()]
        selector = selectors.DefaultSelector()
        for index, stream in enumerate((process.stdout, process.stderr)):
            os.set_blocking(stream.fileno(), False)
            selector.register(stream, selectors.EVENT_READ, index)
        deadline = time.monotonic() + timeout
        try:
            while selector.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise RuntimeError("command deadline")
                for key, _ in selector.select(min(remaining, 0.1)):
                    chunk = os.read(key.fileobj.fileno(), 8192)
                    if not chunk:
                        selector.unregister(key.fileobj)
                        continue
                    output[key.data].extend(chunk)
                    if sum(map(len, output)) > MAX_OUTPUT:
                        raise RuntimeError("command output bound")
            return process.wait(timeout=max(0.001, deadline - time.monotonic())), bytes(output[0]), bytes(output[1])
        finally:
            selector.close()
            if process.poll() is None:
                import signal
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()


class Runner:
    def __init__(self, root):
        self.root = root
        self.deadline = time.monotonic() + 120
        self.commands = []

    def cli(self, extra=()):
        return [str(self.root / "frozen/dutkit"), "--output", "json", "--endpoint",
                "http://127.0.0.1:1", "upgrade", "--plan", "--bundle-dir",
                str(self.root / "bundle"), "--trusted-key-file", str(self.root / "trust.toml"), *extra]

    def run(self, argv):
        allowed = list(openssl_commands(self.root).values())
        allowed += [[str(self.root / "frozen/dutkit"), "--version"], self.cli()]
        allowed += [self.cli([flag]) for flag in ("--apply", "--yes")]
        allowed += [self.cli([flag, value]) for flag, value in (("--url", "https://example.invalid"), ("--db", str(self.root / "forbidden.db")))]
        if argv not in allowed:
            raise ValueError("command not in fixed acceptance allowlist")
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError("shared acceptance deadline")
        self.commands.append([str(part).replace(str(self.root), "$OWNED_ROOT") for part in argv])
        return bounded_process(argv, env={"PATH": "/usr/bin:/bin", "LANG": "C", "LC_ALL": "C", "HOME": str(self.root)}, timeout=min(15, remaining))


def write_private(path, data):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(data)
    path.chmod(0o600)


def require_success(result):
    if result[0] != 0:
        raise AssertionError("fixed acceptance command failed (diagnostics withheld)")
    return result[1]


def validate_rejection(result, *, parser):
    code, out, err = result
    if code != 2 or len(out) + len(err) > MAX_OUTPUT:
        raise AssertionError("negative case exit/output mismatch")
    if parser:
        if out or not err:
            raise AssertionError("expected empty stdout and parser diagnostics")
        return
    try:
        envelope = json.loads(out)
    except (ValueError, UnicodeError) as error:
        raise AssertionError("expected verification error envelope") from error
    if not isinstance(envelope, dict) or envelope.get("error", {}).get("code") != "INVALID_ARGUMENT":
        raise AssertionError("negative case error mismatch")
