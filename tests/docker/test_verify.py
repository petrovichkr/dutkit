"""Host-side context safety checks; no Docker daemon required."""

import importlib.util
import io
from contextlib import redirect_stdout
from pathlib import Path
import tarfile
import tempfile
import subprocess
import sys
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("verify", Path(__file__).with_name("verify.py"))
verify = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verify)


class SnapshotTests(unittest.TestCase):
    def test_release_acceptance_sources_never_include_signing_keys_or_signed_runtime(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            (root / "tests/releases").mkdir(parents=True)
            for name in ["run.py", "test_guards.py", "private.pem", "pin.toml", "manifest.ed25519", "report.json", "dutkit"]:
                (root / "tests/releases" / name).write_text("source or private fixture\n")
            self.assertEqual(verify.source_names(root, []), ["tests/releases/run.py", "tests/releases/test_guards.py"])

    def test_vm_source_allowlist_never_imports_guest_images_keys_or_runtime(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            (root / "tests/vm").mkdir(parents=True)
            for name in ["run.py", "test_run.py", "Dockerfile", "lab.toml", "private.toml", "disk.qcow2", "seed.iso", "guest.key", "credentials.json", "report.json"]:
                (root / "tests/vm" / name).write_text("source or private fixture\n")
            self.assertEqual(verify.source_names(root, []), ["tests/vm/Dockerfile", "tests/vm/lab.toml", "tests/vm/run.py", "tests/vm/test_run.py"])

    def test_toml_example_replaces_deleted_tracked_yaml_in_working_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            (root / "config").mkdir()
            old = root / "config/lab.example.yaml"
            old.write_text("old source\n")
            subprocess.run(["git", "add", "config/lab.example.yaml"], cwd=root, check=True)
            old.unlink()
            (root / "config/lab.example.toml").write_text("schema_version = 1\n")
            (root / "config/topology.example.toml").write_text("schema_version = 1\n")
            (root / "config/private.toml").write_text("not an automatic source\n")
            self.assertEqual(verify.source_names(root, []), [
                "config/lab.example.toml", "config/topology.example.toml",
            ])

    def test_client_harness_sources_but_not_private_artifacts_are_included(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            (root / "tests/clients").mkdir(parents=True)
            (root / "tests/clients/run.py").write_text("# source\n")
            (root / "tests/clients/token.txt").write_text("private\n")
            (root / "tests/clients/config.json").write_text("private\n")
            self.assertEqual(verify.source_names(root, []), ["tests/clients/run.py"])
            self.assertFalse(verify.allowed("tests/clients/config.json"))
            self.assertFalse(verify.allowed("tests/clients/token.txt"))

    def test_cli_rejects_secret_path_before_docker_or_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "context.tar"
            result = subprocess.run(
                [sys.executable, str(Path(verify.__file__)), "--include", ".env",
                 "--snapshot-only", str(archive)], capture_output=True, text=True,
                check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("not an allowed source path", result.stderr)
            self.assertNotIn("RUN docker", result.stdout)
            self.assertFalse(archive.exists())

    def test_build_failure_never_runs_gate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            failure = subprocess.CalledProcessError(1, ["docker", "build"])
            with patch.object(verify, "ROOT", root), patch.object(verify, "run", side_effect=[None, failure]) as run:
                with patch("sys.argv", ["verify.py"]), redirect_stdout(io.StringIO()):
                    with self.assertRaises(subprocess.CalledProcessError):
                        verify.main()
            self.assertEqual(run.call_count, 2)

    def test_runtime_is_offline_unprivileged_and_unmounted(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            with patch.object(verify, "ROOT", root), patch.object(verify, "run") as run:
                with patch("sys.argv", ["verify.py"]), redirect_stdout(io.StringIO()):
                    verify.main()
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual(commands[0], ["docker", "version"])
            runtime = commands[-1]
            self.assertEqual(runtime[:3], ["docker", "run", "--rm"])
            for flag in ["--network=none", "--cap-drop=ALL", "--user=10001:10001",
                         "--security-opt=no-new-privileges"]:
                self.assertIn(flag, runtime)
            for flag in ["--mount", "--volume", "-v", "--device", "--privileged"]:
                self.assertNotIn(flag, runtime)
            self.assertIn("HTTP_PROXY=", runtime)
            self.assertIn("https_proxy=", runtime)

    def test_base_image_digest_matches_dockerfile(self):
        dockerfile = Path(__file__).with_name("Dockerfile").read_text()
        self.assertEqual(dockerfile.splitlines()[0], "FROM " + verify.BASE_IMAGE)

    def test_only_authorized_untracked_sources_are_included(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            (root / "Cargo.toml").write_text("source\n")
            subprocess.run(["git", "add", "Cargo.toml"], cwd=root, check=True)
            (root / "crates").mkdir()
            (root / "crates/new.rs").write_text("source\n")
            (root / "crates/runtime.db").write_text("private\n")
            (root / "crates/local.toml").write_text("private\n")
            (root / ".env").write_text("secret\n")
            (root / "doc").mkdir()
            (root / "doc/new.md").write_text("source\n")
            (root / "tests/transport_probe").mkdir(parents=True)
            (root / "tests/transport_probe/mod.rs").write_text("source\n")
            (root / "tests/other.rs").write_text("not authorized\n")
            (root / "tests/transport_probe/private.json").write_text("private\n")
            expected = ["Cargo.toml", "crates/new.rs", "doc/new.md", "tests/transport_probe/mod.rs"]
            self.assertEqual(verify.source_names(root, []), expected)
            self.assertEqual(verify.source_names(root, ["crates/new.rs"]),
                             expected)
            with self.assertRaises(ValueError):
                verify.source_names(root, [".env"])

    def test_allowlist(self):
        for name in ["Cargo.lock", "crates/core/src/lib.rs", "tests/docker/Dockerfile"]:
            self.assertTrue(verify.allowed(name), name)
        for name in [".git/config", "target/test.rs", "config/runtime.db", ".env",
                     "config/key.pem", "../README.md", "/etc/passwd", "crates/.cargo/config.toml",
                     "crates/.env.toml", "crates/.aws/config.toml"]:
            self.assertFalse(verify.allowed(name), name)

    def test_explicit_regular_files_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text("source\n")
            (root / "README.md").symlink_to(root / "Cargo.toml")
            archive = root / "context.tar"
            with self.assertRaisesRegex(ValueError, "symlink"):
                verify.write_snapshot(root, ["README.md"], archive)
            (root / "real").mkdir()
            (root / "real/lib.rs").write_text("source\n")
            (root / "crates").symlink_to(root / "real", target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "symlink"):
                verify.write_snapshot(root, ["crates/lib.rs"], archive)
            manifest = verify.write_snapshot(root, ["Cargo.toml"], archive)
            self.assertEqual(len(manifest["Cargo.toml"]), 64)
            repeated = root / "repeated.tar"
            verify.write_snapshot(root, ["Cargo.toml"], repeated)
            self.assertEqual(archive.read_bytes(), repeated.read_bytes())
            with tarfile.open(archive) as context:
                self.assertEqual(context.getnames(), ["snapshot/Cargo.toml"])
                item = context.getmembers()[0]
                self.assertEqual((item.uid, item.gid, item.mtime, item.mode), (0, 0, 0, 0o644))


if __name__ == "__main__":
    unittest.main()
