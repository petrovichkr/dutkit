#!/usr/bin/env python3
"""Repository gate: documentation now, documentation and Rust once scaffolded."""

import argparse
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from urllib.parse import unquote, urlsplit


ROOT = Path(__file__).resolve().parents[2]
REQUIRED = (
    "AGENTS.md",
    "README.md",
    "CONTRIBUTING.md",
    "LICENSE",
    "doc/README.md",
    "doc/dutkit-spec.md",
    "doc/roadmap.md",
    ".agents/README.md",
    ".agents/workflows/implement.md",
    ".agents/workflows/review.md",
    ".agents/workflows/verify.md",
    ".agents/templates/adr.md",
    ".agents/templates/handoff.md",
    ".github/workflows/check.yml",
)


def documentation_errors():
    errors = []
    for name in REQUIRED:
        if not (ROOT / name).is_file():
            errors.append(f"missing required file: {name}")
    # Include new, untracked work, but not ignored build/runtime directories.
    result = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
        cwd=ROOT, capture_output=True, check=True,
    )
    names = sorted(set(result.stdout.decode("utf-8").split("\0")) - {""})
    for name in names:
        path = ROOT / name
        if path.suffix != ".md" or not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeError as exc:
            errors.append(f"{name}: invalid UTF-8: {exc}")
            continue
        if text and not text.endswith("\n"):
            errors.append(f"{name}: missing final newline")
        fence = None
        for number, line in enumerate(text.splitlines(), 1):
            if line.rstrip() != line:
                errors.append(f"{name}:{number}: trailing whitespace")
            marker = re.match(r"^\s{0,3}(`{3,}|~{3,})(.*)$", line)
            if marker:
                run, rest = marker.groups()
                if fence is None:
                    fence = run
                elif run[0] == fence[0] and len(run) >= len(fence) and not rest.strip():
                    fence = None
                continue
            if fence:
                continue
            targets = re.findall(r"\]\(\s*(<[^>]+>|[^\s)]+)", line)
            definition = re.match(r"^\s{0,3}\[[^\]]+\]:\s*(<[^>]+>|\S+)", line)
            if definition:
                targets.append(definition.group(1))
            for target in targets:
                target = target.strip("<>")
                parts = urlsplit(target)
                if parts.scheme or parts.netloc or not parts.path:
                    continue
                destination = (path.parent / unquote(parts.path)).resolve()
                if not destination.is_relative_to(ROOT):
                    errors.append(f"{name}:{number}: link escapes repository: {target}")
                elif not destination.exists():
                    errors.append(f"{name}:{number}: missing link target: {target}")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--docs-only", action="store_true", help="skip Rust checks explicitly")
    args = parser.parse_args()
    errors = documentation_errors()
    if errors:
        for error in errors:
            print(f"FAIL {error}", file=sys.stderr)
        return 1
    print("PASS repository structure and documentation", flush=True)
    if args.docs_only:
        print("SKIP Rust checks: --docs-only requested")
        return 0
    if not (ROOT / "Cargo.toml").exists():
        print("SKIP Rust checks: no Cargo workspace yet (design phase)")
        return 0
    for name in ("Cargo.lock", "rust-toolchain.toml"):
        if not (ROOT / name).is_file():
            print(f"FAIL workspace requires {name}", file=sys.stderr)
            return 1
    with (ROOT / "rust-toolchain.toml").open("rb") as source:
        toolchain = tomllib.load(source).get("toolchain", {})
    if not re.fullmatch(r"\d+\.\d+\.\d+", str(toolchain.get("channel", ""))):
        print("FAIL pin a concrete stable toolchain (e.g. 1.XX.Y)", file=sys.stderr)
        return 1
    if not {"rustfmt", "clippy"}.issubset(toolchain.get("components", [])):
        print("FAIL toolchain components must include rustfmt and clippy", file=sys.stderr)
        return 1
    if not shutil.which("cargo"):
        print("FAIL Cargo is required for workspace checks", file=sys.stderr)
        return 1
    commands = (
        ["cargo", "fmt", "--check"],
        ["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"],
        ["cargo", "test", "--workspace", "--locked"],
    )
    for command in commands:
        print("RUN " + " ".join(command), flush=True)
        result = subprocess.run(command, cwd=ROOT, check=False)
        if result.returncode:
            print("FAIL " + " ".join(command), file=sys.stderr)
            return 1
    print("PASS Rust workspace checks")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"FAIL repository gate: {error}", file=sys.stderr)
        sys.exit(1)
