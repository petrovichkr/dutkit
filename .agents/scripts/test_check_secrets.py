"""Publication preflight regressions; test credentials are constructed, never live."""
import importlib.util
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location("check_secrets", Path(__file__).with_name("check_secrets.py"))
scanner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(scanner)


class SecretTests(unittest.TestCase):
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
