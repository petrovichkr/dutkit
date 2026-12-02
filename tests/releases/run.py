#!/usr/bin/env python3
"""Explicit actual-binary offline acceptance; never compiles or installs anything."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile

import harness as h


def snapshot(root):
    entries = {}
    for path in [root, *sorted(root.rglob("*"))]:
        meta = path.lstat()
        name = str(path.relative_to(root))
        entries[name] = (meta.st_mode, meta.st_uid, meta.st_gid, meta.st_dev,
                         meta.st_ino, meta.st_nlink, meta.st_size,
                         meta.st_mtime_ns, meta.st_ctime_ns,
                         h.digest(path)[1] if path.is_file() and not path.is_symlink() else None)
    return entries


def accept(cli, daemon):
    # Keep the private evidence directory; no recursive removal, private key publication,
    # service launch, archive processing, URL handling, or host discovery.
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    root = Path(tempfile.mkdtemp(prefix="dutkit-releases-", dir=parent))
    root.chmod(0o700)
    report = {"status": "FAIL", "scope": "ephemeral TEST KEY candidate; NOT an official release", "checks": []}
    runner = h.Runner(root)
    try:
        (root / "frozen").mkdir(mode=0o700)
        (root / "bundle").mkdir(mode=0o700)
        artifacts = {name: h.freeze(source, root / "frozen" / name)
                     for name, source in (("dutkit", cli), ("dutkitd", daemon))}
        report["input_artifacts"] = {name: {"size_bytes": value[0], "sha256": value[1]} for name, value in artifacts.items()}
        header = (root / "frozen/dutkit").open("rb")
        with header:
            raw = header.read(64)
        if len(raw) != 64 or raw[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", raw, 16)[0] not in (2, 3):
            raise ValueError("expected Linux ELF64 little-endian binary")
        machine = struct.unpack_from("<H", raw, 18)[0]
        arch = {62: "x86_64", 183: "aarch64"}.get(machine)
        if arch is None:
            raise ValueError("unsupported ELF machine")
        for name in artifacts:
            shutil.copyfile(root / "frozen" / name, root / "bundle" / name)
            (root / "bundle" / name).chmod(0o600)
        openssl = Path("/usr/bin/openssl")
        h.input_stat(openssl)
        if openssl.stat().st_uid != 0 or openssl.stat().st_mode & 0o022:
            raise ValueError("unsafe local OpenSSL executable")
        commands = h.openssl_commands(root)
        report["openssl_version"] = h.require_success(runner.run(commands["version"])).decode().strip()
        for command in ("generate", "public"):
            h.require_success(runner.run(commands[command]))
        (root / "private.pem").chmod(0o600)
        key = h.raw_public_key((root / "public.der").read_bytes())
        trust = f'schema_version = 1\npublic_key_ed25519 = "{key.hex()}"\n'.encode()
        h.write_private(root / "trust.toml", trust)
        base = h.manifest(arch, artifacts)

        def signed(raw):
            h.write_private(root / "bundle/manifest.toml", raw)
            h.write_private(root / "message.bin", h.message(raw))
            h.require_success(runner.run(commands["sign"]))
            (root / "bundle/manifest.ed25519").chmod(0o600)
            h.require_success(runner.run(commands["verify"]))

        signed(base)
        report["checks"].append("independent_openssl_sign_verify")
        report["cli_version"] = h.require_success(runner.run([str(root / "frozen/dutkit"), "--version"])).decode().strip()

        def review():
            before = snapshot(root)
            result = runner.run(runner.cli())
            if before != snapshot(root):
                raise AssertionError("review mutated input")
            envelope = json.loads(h.require_success(result))
            if envelope.get("ok") is not True or not isinstance(envelope.get("data"), dict):
                raise AssertionError("invalid positive envelope")
            return envelope["data"]

        data = review()
        # Inspect the actual review DTO, not a harness-generated substitute.
        for name in ("signature_verified", "release_authenticity_verified"):
            if data.get(name) is not True:
                raise AssertionError("missing verified review flag")
        for name in ("application_available", "runtime_database_inspected", "migration_supported", "installed_state_checked", "active_operations_checked", "os_compatibility_verified", "rollback_available"):
            if data.get(name) is not False:
                raise AssertionError("review overclaims operational readiness")
        expected = {"trust_source": "explicit_local_public_key", "key_sha256": hashlib.sha256(key).hexdigest(),
                    "manifest_sha256": hashlib.sha256(base).hexdigest(), "version": "0.1.1", "target_os": "debian13", "target_arch": arch, "runtime_schema": 3}
        for name, value in expected.items():
            if data.get(name) != value:
                raise AssertionError("review metadata mismatch: " + name)
        actual = {item["name"]: (item["size_bytes"], item["sha256"]) for item in data["artifacts"]}
        if actual != artifacts or len(data["artifacts"]) != 2:
            raise AssertionError("artifact review mismatch")
        if not isinstance(data.get("plan_digest"), str) or not re.fullmatch("[0-9a-f]{64}", data["plan_digest"]) or review()["plan_digest"] != data["plan_digest"]:
            raise AssertionError("plan digest not stable")
        report["review"] = {**expected, "plan_digest": data["plan_digest"]}
        report["checks"].append("actual_cli_positive_repeat_no_mutation")

        def negative(name, extra=()):
            before = snapshot(root)
            code, out, err = runner.run(runner.cli(extra))
            h.validate_rejection((code, out, err), parser=bool(extra))
            if before != snapshot(root):
                raise AssertionError("negative case mutated input")
            diagnostics = out + err
            signature = (root / "bundle/manifest.ed25519").read_bytes()
            if (key.hex().encode() in diagnostics or key in diagnostics
                    or signature in diagnostics or base in diagnostics
                    or b"PRIVATE KEY" in diagnostics or str(root).encode() in diagnostics):
                raise AssertionError("negative diagnostics leaked fixture data")
            if (root / "forbidden.db").exists():
                raise AssertionError("unsupported flag created database")
            report["checks"].append(name)

        baseline_signature = (root / "bundle/manifest.ed25519").read_bytes()
        h.write_private(root / "trust.toml", trust.replace(key.hex().encode(), b"01" * 32))
        negative("wrong_key")
        h.write_private(root / "trust.toml", trust)
        h.write_private(root / "bundle/manifest.ed25519", bytes([baseline_signature[0] ^ 1]) + baseline_signature[1:])
        negative("wrong_signature")
        h.write_private(root / "bundle/manifest.ed25519", baseline_signature)
        h.write_private(root / "bundle/manifest.toml", base + b"\n")
        negative("tampered_manifest")
        signed(base)
        artifact = root / "bundle/dutkitd"
        with artifact.open("r+b") as stream:
            first = stream.read(1)
            stream.seek(0)
            stream.write(bytes([first[0] ^ 1]))
        negative("tampered_artifact")
        shutil.copyfile(root / "frozen/dutkitd", artifact)
        artifact.chmod(0o600)
        variants = {
            "wrong_os": base.replace(b'"debian13"', b'"other"'),
            "wrong_arch": base.replace(arch.encode(), ("aarch64" if arch == "x86_64" else "x86_64").encode()),
            "schema_2": base.replace(b"runtime_schema = 3", b"runtime_schema = 2"),
            "schema_4": base.replace(b"runtime_schema = 3", b"runtime_schema = 4"),
            "unknown_field": b"unexpected = true\n" + base,
            "script_field": b'install_script = "script.sh"\n' + base,
            "path_artifact": base.replace(b'name = "dutkitd"', b'name = "../dutkitd"'),
            "duplicate_artifact": base.replace(b'name = "dutkitd"', b'name = "dutkit"'),
            "extra_artifact": base + b'\n[[artifacts]]\nname = "script"\nsize_bytes = 1\nsha256 = "' + b"0" * 64 + b'"\n',
        }
        for version in ("01.1.1", "0.1", "0.1.1-rc1", "4294967296.1.1"):
            variants["invalid_version_" + version] = base.replace(b'"0.1.1"', ('"' + version + '"').encode())
        for name, raw in variants.items():
            signed(raw)
            negative(name)
        signed(base)
        extra = root / "bundle/extra"
        extra.mkdir(mode=0o700)
        h.write_private(extra / "nested", b"not executable")
        negative("nested_extra")
        (extra / "nested").unlink()
        extra.rmdir()
        (root / "bundle").chmod(0o750)
        negative("wrong_bundle_mode")
        (root / "bundle").chmod(0o700)
        (root / "bundle/manifest.toml").chmod(0o644)
        negative("wrong_manifest_mode")
        (root / "bundle/manifest.toml").chmod(0o600)
        (root / "bundle/manifest.ed25519").chmod(0o644)
        negative("wrong_signature_mode")
        (root / "bundle/manifest.ed25519").chmod(0o600)
        (root / "trust.toml").chmod(0o644)
        negative("wrong_key_mode")
        (root / "trust.toml").chmod(0o600)
        (root / "trust.toml").rename(root / "saved-trust.toml")
        (root / "trust.toml").symlink_to(root / "saved-trust.toml")
        negative("symlink_key")
        (root / "trust.toml").unlink()
        (root / "saved-trust.toml").rename(root / "trust.toml")
        artifact.unlink()
        artifact.symlink_to(root / "frozen/dutkitd")
        negative("symlink_artifact")
        artifact.unlink()
        os.link(root / "frozen/dutkitd", artifact)
        negative("hardlink_artifact")
        artifact.unlink()
        shutil.copyfile(root / "frozen/dutkitd", artifact)
        artifact.chmod(0o600)
        for flag, extra_args in (("apply", ["--apply"]), ("yes", ["--yes"]), ("url", ["--url", "https://example.invalid"]), ("db", ["--db", str(root / "forbidden.db")])):
            negative("unsupported_" + flag, extra_args)
        review()
        report["status"] = "PASS"
    except Exception as error:
        # Do not echo arbitrary subprocess, parser, key, signature or path values.
        report["failure_category"] = type(error).__name__
        raise
    finally:
        report["commands"] = runner.commands
        h.write_private(root / "report.json", (json.dumps(report, indent=2) + "\n").encode())
        print("Private report: " + str(root / "report.json"))
    return root


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--dutkit", required=True, type=Path)
    parser.add_argument("--dutkitd", required=True, type=Path)
    args = parser.parse_args()
    try:
        accept(args.dutkit.absolute(), args.dutkitd.absolute())
    except Exception as error:
        raise SystemExit("offline acceptance failed: " + type(error).__name__) from None


if __name__ == "__main__":
    main()
