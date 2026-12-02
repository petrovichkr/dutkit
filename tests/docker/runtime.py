#!/usr/bin/env python3
"""Offline host-build/container-runtime smoke; NOT a Docker source-build gate."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tarfile
import tempfile
import uuid

import verify


BASE = "sha256:8a8dfe5b70f81bddb081ca4abfdc699a47d0567f2fe4f74209de0448b95a71d5"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def artifacts(output, target, tests):
    found = {}
    for line in output.splitlines():
        entry = json.loads(line)
        if entry.get("reason") != "compiler-artifact" or not entry.get("executable"):
            continue
        if bool(entry["profile"]["test"]) != tests:
            continue
        path = Path(entry["executable"])
        if not path.resolve().is_relative_to(target.resolve()) or path.is_symlink():
            raise ValueError(f"artifact outside owned target: {path}")
        found[str(path)] = {"target": entry["target"]["name"], "sha256": sha(path)}
    if not found:
        raise ValueError("Cargo reported no executable artifacts")
    return found


def add_bytes(archive, path, data, executable=False):
    item = tarfile.TarInfo(str(path).lstrip("/"))
    item.uid = item.gid = 10001
    item.mode = 0o755 if executable else 0o644
    item.mtime = 0
    item.size = len(data)
    archive.addfile(item, io.BytesIO(data))


def runtime_tar(destination, source, source_names, executables, runner):
    paths = [source / name for name in source_names] + [Path(path) for path in executables]
    paths.append(runner)
    directories = {source / "target", runner.parent}
    for path in paths:
        directories.update(parent for parent in path.parents if parent != Path("/"))
    with tarfile.open(destination, "w") as archive:
        for directory in sorted(directories, key=lambda path: (len(path.parts), str(path))):
            # /tmp belongs to the base image; never change its sticky-bit mode.
            if directory == Path("/tmp"):
                continue
            item = tarfile.TarInfo(str(directory).lstrip("/"))
            item.type = tarfile.DIRTYPE
            item.uid = item.gid = 10001
            item.mode = 0o755
            archive.addfile(item)
        for path in paths:
            add_bytes(archive, path, path.read_bytes(), str(path) in executables or path == runner)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--include", action="append", default=[])
    args = parser.parse_args()
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    owned = Path(tempfile.mkdtemp(prefix="dutkit-runtime-", dir=parent))
    report = {"kind": "host-build/container-runtime-smoke", "base": BASE,
              "owned_directory": str(owned), "status": "incomplete"}
    report_path = owned / "report.json"
    container = "dutkit-runtime-" + uuid.uuid4().hex
    created = False
    try:
        report["docker_version"] = json.loads(subprocess.check_output(
            ["docker", "version", "--format", "{{json .}}"], text=True))
        inspect = subprocess.check_output(["docker", "image", "inspect", BASE], text=True)
        image = json.loads(inspect)[0]
        report["base_platform"] = {key: image[key] for key in ("Id", "Os", "Architecture")}
        snapshot = owned / "source.tar"
        report["source_files"] = verify.write_snapshot(verify.ROOT, verify.source_names(verify.ROOT, args.include), snapshot)
        report["source_snapshot_sha256"] = sha(snapshot)
        with tarfile.open(snapshot) as archive:
            archive.extractall(owned, filter="data")
        source = owned / "snapshot"
        (source / "target").mkdir()
        target = owned / "build"
        env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_NET_OFFLINE="true")
        report["rustc"] = subprocess.check_output(["rustc", "--version", "--verbose"], cwd=source, env=env, text=True)
        report["build_commands"] = []
        collected = []
        for command, tests in [
            (["cargo", "test", "--workspace", "--locked", "--offline", "--no-run", "--message-format=json"], True),
            (["cargo", "build", "--workspace", "--bins", "--locked", "--offline", "--message-format=json"], False),
        ]:
            report["build_commands"].append(command)
            print("HOST BUILD " + shlex.join(command), flush=True)
            result = subprocess.run(command, cwd=source, env=env, text=True, capture_output=True, timeout=600)
            print(result.stderr, end="", flush=True)
            (owned / ("test-build.jsonl" if tests else "bin-build.jsonl")).write_text(result.stdout)
            result.check_returncode()
            collected.append(artifacts(result.stdout, target, tests))
        test_exes, binaries = collected
        cli = next(path for path, meta in binaries.items() if meta["target"] == "dutkit")
        report["test_executables"] = test_exes
        report["binaries"] = binaries
        report["runtime_cases"] = [*sorted(test_exes), "dutkit --help",
                                   "dutkit --output json config validate --file config/lab.example.toml"]
        runner = owned / "run.sh"
        lines = ["#!/bin/sh", "set -eu", "id", "uname -m", "ldd --version", "cd " + shlex.quote(str(source))]
        for executable in sorted(test_exes):
            lines += ["echo " + shlex.quote("CASE " + executable), shlex.quote(executable) + " --nocapture"]
        lines += ["echo CASE dutkit-help", shlex.quote(cli) + " --help",
                  "echo CASE dutkit-config-json", shlex.quote(cli) + " --output json config validate --file config/lab.example.toml"]
        runner.write_text("\n".join(lines) + "\n")
        payload = owned / "runtime.tar"
        runtime_tar(payload, source, report["source_files"], {**test_exes, **binaries}, runner)
        report["runtime_tar_sha256"] = sha(payload)
        proxy_env = []
        for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"):
            proxy_env += ["--env", name + "=", "--env", name.lower() + "="]
        command = ["docker", "create", "--pull=never", "--name", container,
                   "--network=none", "--cap-drop=ALL", "--security-opt=no-new-privileges",
                   "--user=10001:10001", "--pids-limit=256", "--memory=2g", "--cpus=2",
                   "--label", "org.dutkit.test=runtime-smoke", *proxy_env,
                   BASE, "/bin/sh", str(runner)]
        report["create_command"] = command
        verify.run(command)
        created = True
        with payload.open("rb") as stream:
            verify.run(["docker", "cp", "--archive", "-", container + ":/"], stdin=stream)
        run = subprocess.run(["docker", "start", "--attach", container], text=True,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=600)
        (owned / "runtime.log").write_text(run.stdout)
        print(run.stdout, end="", flush=True)
        report["libtest_summaries"] = re.findall(r"^test result: .*", run.stdout, flags=re.MULTILINE)
        report["passed_rust_tests"] = sum(map(int, re.findall(r"^test result: ok\. (\d+) passed", run.stdout, flags=re.MULTILINE)))
        state = json.loads(subprocess.check_output(["docker", "inspect", container], text=True))[0]["State"]
        report["container_state"] = state
        report["attach_exit_code"] = run.returncode
        if run.returncode or state["ExitCode"] or state["OOMKilled"]:
            raise ValueError("runtime smoke failed; see retained runtime.log/report.json")
        report["status"] = "pass"
    except Exception as error:
        report["status"] = "fail"
        report["error"] = str(error)
        raise
    finally:
        report_path.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        print("REPORT " + str(report_path), flush=True)
        if created:
            verify.run(["docker", "rm", "--force", container])
    print("PASS runtime portability smoke (NOT source-build/gate)")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f"FAIL runtime smoke: {error}") from error
