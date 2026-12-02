#!/usr/bin/env python3
"""Build an allowlisted snapshot and run the default gate offline in Docker."""

import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import tarfile
import tempfile
import uuid


ROOT = Path(__file__).resolve().parents[2]
BASE_IMAGE = "rust:1.88.0-bookworm@sha256:af306cfa71d987911a781c37b59d7d67d934f49684058f96cf72079c3626bfe0"
ROOT_FILES = {
    "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "AGENTS.md", "README.md",
    "CONTRIBUTING.md", "LICENSE", ".gitignore", ".editorconfig",
}
SUFFIXES = {".rs", ".toml", ".sql", ".yaml", ".yml", ".md", ".py", ".sh", ".svg", ".png"}
TREES = {"crates", "doc", "config", ".agents", ".github"}


def allowed(name):
    path = PurePosixPath(name)
    if path.is_absolute() or ".." in path.parts or not path.parts:
        return False
    forbidden = {".git", "target", ".cargo", ".ssh", ".aws", ".azure", ".gnupg", ".kube", "__pycache__"}
    if any(part in forbidden or part == ".env" or part.startswith(".env.") for part in path.parts):
        return False
    if path.parts[:2] in {("tests", "topology"), ("tests", "vm")}:
        return path.suffix == ".py" or name in {"tests/topology/Dockerfile", "tests/vm/Dockerfile", "tests/vm/lab.toml"}
    if path.parts[:2] == ("tests", "releases"):
        return path.suffix == ".py"
    return name in ROOT_FILES or (
        (path.parts[0] in TREES or path.parts[:2] == ("tests", "docker")
         or (path.parts[:2] == ("tests", "transport_probe") and path.suffix == ".rs")
         or (path.parts[:2] == ("tests", "clients") and path.suffix == ".py"))
        and (path.suffix in SUFFIXES or name == "tests/docker/Dockerfile")
    )


def source_names(root, includes):
    tracked = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    # Snapshot the working tree, including deletions, not the old index contents.
    # Preserve symlink names so write_snapshot rejects them rather than hiding them.
    names = {name for name in tracked.decode().split("\0") if name and allowed(name)
             and ((root / name).exists() or (root / name).is_symlink())}
    for name in ("config/lab.example.toml", "config/topology.example.toml"):
        if (root / name).exists() or (root / name).is_symlink():
            names.add(name)
    # Concurrent Rust slices are authorized inputs, including new modules/tests.
    # Never include arbitrary untracked files, caches or developer configuration.
    for path in root.joinpath("crates").rglob("*"):
        name = path.relative_to(root).as_posix()
        is_source = path.suffix in {".rs", ".sql"} or path.name == "Cargo.toml"
        if path.is_file() and allowed(name) and is_source:
            names.add(name)
    # Include source documentation/harness additions that tracked links may use.
    for tree in ("doc", ".agents"):
        for path in root.joinpath(tree).rglob("*"):
            name = path.relative_to(root).as_posix()
            is_harness_script = name.startswith(".agents/scripts/") and path.suffix == ".py"
            if path.is_file() and allowed(name) and (path.suffix == ".md" or is_harness_script):
                names.add(name)
    for path in root.joinpath("tests/transport_probe").rglob("*.rs"):
        name = path.relative_to(root).as_posix()
        if path.is_file() and allowed(name):
            names.add(name)
    for path in root.joinpath("tests/clients").rglob("*.py"):
        name = path.relative_to(root).as_posix()
        if path.is_file() and allowed(name):
            names.add(name)
    for tree in ("tests/topology", "tests/vm", "tests/releases"):
        for path in root.joinpath(tree).rglob("*"):
            name = path.relative_to(root).as_posix()
            if path.is_file() and allowed(name):
                names.add(name)
    own = [*root.joinpath("tests/docker").rglob("*"), root / "doc/docker-tests.md"]
    for path in own:
        name = path.relative_to(root).as_posix()
        if path.is_file() and allowed(name):
            names.add(name)
    for name in includes:
        if not allowed(name):
            raise ValueError(f"not an allowed source path: {name}")
        names.add(name)
    return sorted(names)


def write_snapshot(root, names, destination):
    manifest = {}
    with tarfile.open(destination, "w") as archive:
        for name in names:
            path = root / name
            # Do not dereference a symlink, including one in a parent directory.
            if not allowed(name) or not path.resolve().is_relative_to(root.resolve()):
                raise ValueError(f"source escapes allowlist: {name}")
            if any(parent.is_symlink() for parent in [path, *path.parents]):
                raise ValueError(f"symlink source is forbidden: {name}")
            if not path.is_file():
                raise ValueError(f"source missing or not a regular file: {name}")
            data = path.read_bytes()
            manifest[name] = hashlib.sha256(data).hexdigest()
            info = tarfile.TarInfo("snapshot/" + name)
            info.size = len(data)
            info.mode = 0o644
            info.mtime = 0
            archive.addfile(info, io.BytesIO(data))
    return manifest


def run(command, **kwargs):
    print("RUN " + " ".join(map(str, command)), flush=True)
    kwargs.setdefault("timeout", 600)
    subprocess.run(command, check=True, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--include", action="append", default=[], metavar="PATH",
                        help="explicit additional repository-relative source file (repeatable)")
    parser.add_argument("--snapshot-only", type=Path, metavar="TAR",
                        help="write/review the context without contacting Docker")
    args = parser.parse_args()
    names = source_names(ROOT, args.include)
    if args.snapshot_only:
        manifest = write_snapshot(ROOT, names, args.snapshot_only)
        print(json.dumps(manifest, indent=2, sort_keys=True))
        print("SNAPSHOT_SHA256 " + hashlib.sha256(args.snapshot_only.read_bytes()).hexdigest()
              + " (working files, not a commit)")
        return
    run(["docker", "version"])
    print("BASE " + BASE_IMAGE, flush=True)
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    with tempfile.TemporaryDirectory(prefix="dutkit-docker-", dir=parent) as temporary:
        context = Path(temporary) / "context.tar"
        manifest = write_snapshot(ROOT, names, context)
        snapshot_hash = hashlib.sha256(context.read_bytes()).hexdigest()
        print("SNAPSHOT_SHA256 " + snapshot_hash + " (working files, not a commit)", flush=True)
        print("SNAPSHOT " + json.dumps(manifest, sort_keys=True), flush=True)
        image = "dutkit-mock-verify:" + uuid.uuid4().hex
        # A unique tag and container-local caches avoid touching other workloads.
        # Retain the image/build cache for inspection; never prune shared resources.
        with context.open("rb") as source:
            run(["docker", "build", "--tag", image, "--label", "org.dutkit.test=mock-verify",
                 "--label", "org.dutkit.snapshot-sha256=" + snapshot_hash,
                 "--file", "snapshot/tests/docker/Dockerfile", "-"], stdin=source)
        run(["docker", "image", "inspect", image, "--format", "{{.Id}} {{.Os}}/{{.Architecture}}"])
        print("IMAGE retained for inspection: " + image, flush=True)
        # Docker client proxy defaults must not redirect local fixtures or inject
        # workstation proxy credentials into the test runtime.
        proxy_env = []
        for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"):
            proxy_env.extend(["--env", name + "=", "--env", name.lower() + "="])
        run(["docker", "run", "--rm", "--network=none", "--cap-drop=ALL",
             "--label", "org.dutkit.test=mock-verify",
             "--security-opt=no-new-privileges", "--pids-limit=256", "--memory=2g",
             "--cpus=2", "--user=10001:10001", *proxy_env, image])


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f"FAIL Docker verification: {error}") from error
