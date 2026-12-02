"""Publication preflight regressions; test credentials are constructed, never live."""
import importlib.util
import contextlib
import io
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("check_secrets", Path(__file__).with_name("check_secrets.py"))
scanner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(scanner)


class SecretTests(unittest.TestCase):
    def test_history_paths_are_checked_even_when_blob_is_shared_and_runtime_file_was_deleted(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def git(*args):
                subprocess.run(["git", *args], cwd=root, check=True, capture_output=True)
            def commit(message):
                git("-c", "core.hooksPath=/dev/null", "-c", "user.name=Scanner Fixture",
                    "-c", "user.email=scanner@example.invalid", "commit", "-qm", message)
            git("init", "-q")
            (root / "README.md").write_bytes(b"")
            git("add", "README.md")
            commit("source")
            (root / "runtime.sqlite").write_bytes(b"")
            git("add", "runtime.sqlite")
            commit("runtime")
            (root / "runtime.sqlite").unlink()
            git("add", "-u")
            commit("remove runtime")
            with patch.object(scanner, "ROOT", root), contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(scanner.main(), 1)
            self.assertIn("runtime.sqlite", output.getvalue())

    def test_patterns_find_credentials_without_returning_the_value(self):
        value = b"ghp_" + b"A" * 36
        self.assertIn("github-token", scanner.detect(value))
        self.assertNotIn(value.decode(), repr(scanner.detect(value)))
        private_key = b"-----BEGIN " + b"OPENSSH PRIVATE KEY-----"
        self.assertIn("private-key", scanner.detect(private_key))
        self.assertFalse(scanner.detect(b"sha256:" + b"a" * 64))

    def test_runtime_and_key_paths_are_never_publication_sources(self):
        for path in ["runtime/runtime.sqlite", "private/key.pem", "credentials.json", ".env.local", "token.txt"]:
            self.assertTrue(scanner.forbidden_path(path), path)
        for path in ["Cargo.lock", "crates/dutkitd/tests/auth_file.rs", "doc/credential-admin.md"]:
            self.assertFalse(scanner.forbidden_path(path), path)


if __name__ == "__main__":
    unittest.main()
