"""Exercise the gate in disposable repositories without real Cargo or hardware."""

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("check.py")
SPEC = importlib.util.spec_from_file_location("gate", SCRIPT)
GATE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GATE)


class GateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        for name in GATE.REQUIRED:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("# Fixture\n", encoding="utf-8")
        self.script = self.root / ".agents/scripts/check.py"
        self.script.parent.mkdir(parents=True)
        self.script.write_bytes(SCRIPT.read_bytes())

    def run_gate(self, *args, env=None):
        return subprocess.run(
            [sys.executable, str(self.script), *args],
            cwd=self.root.parent, capture_output=True, text=True, env=env,
        )

    def test_design_phase_and_relative_links_from_other_directory(self):
        (self.root / ".agents/README.md").write_text(
            "[Root](../README.md)\n```text\n[Example](missing.md)\n```\n",
            encoding="utf-8",
        )
        result = self.run_gate()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("SKIP Rust checks: no Cargo workspace", result.stdout)

    def test_broken_reference_link_fails(self):
        (self.root / "README.md").write_text(
            "[Guide][guide]\n\n[guide]: missing.md\n", encoding="utf-8"
        )
        result = self.run_gate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing link target: missing.md", result.stderr)

    def test_workspace_without_lockfile_fails(self):
        (self.root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
        result = self.run_gate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires Cargo.lock", result.stderr)

    def test_failed_clippy_stops_gate_before_tests(self):
        (self.root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
        (self.root / "Cargo.lock").touch()
        (self.root / "rust-toolchain.toml").write_text(
            '[toolchain]\nchannel = "1.85.0"\n'
            'components = ["rustfmt", "clippy"]\n', encoding="utf-8",
        )
        fake_bin = self.root / "fake-bin"
        fake_bin.mkdir()
        cargo = fake_bin / "cargo"
        cargo.write_text(
            '#!/bin/sh\n[ "$1" != clippy ]\n', encoding="utf-8"
        )
        cargo.chmod(0o755)
        env = dict(os.environ, PATH=str(fake_bin) + os.pathsep + os.environ.get("PATH", ""))
        result = self.run_gate(env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("RUN cargo fmt --check", result.stdout)
        self.assertIn("FAIL cargo clippy", result.stderr)
        self.assertNotIn("RUN cargo test", result.stdout)


if __name__ == "__main__":
    unittest.main()
