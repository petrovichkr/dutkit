#!/usr/bin/env python3
"""Read-only publication preflight. Pattern checks are not a full secret audit."""
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
PATTERNS = {
    "private-key": re.compile(rb"-----BEGIN (?:RSA |EC |DSA |OPENSSH |ENCRYPTED )?PRIVATE KEY-----"),
    "github-token": re.compile(rb"(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{40,})"),
    "aws-access-key": re.compile(rb"(?:AKIA|ASIA)[A-Z0-9]{16}"),
    "api-secret": re.compile(rb"\bsk-[A-Za-z0-9_-]{24,}"),
}
MAX_BLOB = 32 * 1024 * 1024


def detect(data):
    """Return rule names only; never include matched credential values."""
    return [name for name, pattern in PATTERNS.items() if pattern.search(data)]


def forbidden_path(name):
    path = PurePosixPath(name)
    basename = path.name.lower()
    return (
        basename == ".env" or basename.startswith(".env.")
        or basename in {"credentials.json", "operators.json", "token", "token.txt", "id_rsa", "id_ed25519"}
        or basename.endswith((".sqlite", ".sqlite3", ".sqlite-wal", ".sqlite-shm", ".sqlite-journal",
                              ".db", ".dutkit-lock", ".pem", ".key", ".p12", ".pfx"))
        or any(part in {".ssh", ".aws", ".gnupg", "__pycache__"} for part in path.parts)
    )


def git(*args, input=None):
    return subprocess.run(["git", *args], cwd=ROOT, input=input, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, check=True, timeout=120).stdout


def main():
    findings = []
    files = git("ls-files", "--cached", "--others", "--exclude-standard", "-z").split(b"\0")
    checked_files = 0
    for raw in filter(None, files):
        name = raw.decode("utf-8", errors="strict")
        path = ROOT / name
        if forbidden_path(name):
            findings.append({"scope": "working-tree", "path": name, "rule": "forbidden-runtime-path"})
        # Tracked deletions are not publication inputs. A symlink is checked as
        # link text only; never follow it into a private file outside the repo.
        if not path.exists() and not path.is_symlink():
            continue
        if path.is_symlink():
            findings.append({"scope": "working-tree", "path": name, "rule": "symlink-review-required"})
            continue
        if path.stat().st_size > MAX_BLOB:
            findings.append({"scope": "working-tree", "path": name, "rule": "oversized-unscanned"})
            continue
        checked_files += 1
        for rule in detect(path.read_bytes()):
            findings.append({"scope": "working-tree", "path": name, "rule": rule})

    # Git deduplicates blob objects. A harmless file and a deleted runtime file
    # may share identical bytes, so object names alone do not cover every path.
    historical_paths = {name.strip(b"\n").decode("utf-8", errors="strict")
                        for name in git("log", "--all", "--format=", "--name-only", "--no-renames", "-z").split(b"\0")
                        if name.strip(b"\n")}
    for name in sorted(historical_paths):
        if forbidden_path(name):
            findings.append({"scope": "history-path", "path": name, "rule": "forbidden-runtime-path"})
    objects = {}
    for line in git("rev-list", "--objects", "--all").splitlines():
        fields = line.split(b" ", 1)
        objects[fields[0]] = fields[1].decode("utf-8", errors="replace") if len(fields) == 2 else None
    checked_blobs = 0
    if objects:
        info = git("cat-file", "--batch-check=%(objectname) %(objecttype) %(objectsize)", input=b"\n".join(objects) + b"\n")
        for line in info.splitlines():
            oid, kind, size = line.split()
            if kind not in {b"blob", b"commit"}:
                continue
            name = objects[oid]
            if int(size) > MAX_BLOB:
                findings.append({"scope": "history", "object": oid.decode(), "rule": "oversized-unscanned"})
                continue
            data = git("cat-file", kind.decode(), oid.decode())
            checked_blobs += int(kind == b"blob")
            for rule in detect(data):
                findings.append({"scope": "history", "object": oid.decode(), "path": name, "rule": rule})
    print(json.dumps({"ok": not findings, "working_files": checked_files,
                      "history_blobs": checked_blobs, "history_paths": len(historical_paths),
                      "rules": list(PATTERNS), "findings": findings}, sort_keys=True))
    return 1 if findings else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError):
        print(json.dumps({"ok": False, "error": "publication scan could not finish; no values disclosed"}))
        sys.exit(1)
