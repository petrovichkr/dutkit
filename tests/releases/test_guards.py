"""Pure offline guards: no OpenSSL, network, Docker, or product execution."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import harness


def temporary_directory():
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    return tempfile.TemporaryDirectory(prefix="dutkit-releases-guard-", dir=parent)


class Guards(unittest.TestCase):
    def test_domain_preserves_exact_bytes(self):
        self.assertEqual(harness.message(b"a\r\n"), b"DutKit release manifest v1\0a\r\n")

    def test_der_extracts_only_ed25519(self):
        self.assertEqual(harness.raw_public_key(bytes.fromhex("302a300506032b6570032100") + b"x" * 32), b"x" * 32)

    def test_der_rejects_wrong_algorithm(self):
        with self.assertRaises(ValueError):
            harness.raw_public_key(bytes.fromhex("302a300506032b6571032100") + b"x" * 32)

    def test_der_rejects_trailing_or_short_bytes(self):
        for data in (b"", bytes.fromhex("302a300506032b6570032100") + b"x" * 31,
                     bytes.fromhex("302a300506032b6570032100") + b"x" * 33):
            with self.assertRaises(ValueError):
                harness.raw_public_key(data)

    def test_fixed_names_only(self):
        for name in ("../dutkit", "/dutkit", "x", "dutkit/x"):
            with self.assertRaises(ValueError):
                harness.fixed_path(Path("/owned"), name)

    def test_fixed_name_positive(self):
        self.assertEqual(harness.fixed_path(Path("/owned"), "dutkit"), Path("/owned/dutkit"))

    def test_regular_input(self):
        with temporary_directory() as root:
            p = Path(root) / "input"
            p.write_bytes(b"abc")
            self.assertEqual(harness.input_stat(p).st_size, 3)

    def test_symlink_input_rejected(self):
        with temporary_directory() as root:
            p = Path(root) / "input"
            p.symlink_to("missing")
            with self.assertRaises(ValueError):
                harness.input_stat(p)

    def test_hardlink_input_rejected(self):
        with temporary_directory() as root:
            p = Path(root) / "input"
            p.write_bytes(b"x")
            os.link(p, Path(root) / "other")
            with self.assertRaises(ValueError):
                harness.input_stat(p)

    def test_directory_input_rejected(self):
        with temporary_directory() as root:
            with self.assertRaises(ValueError):
                harness.input_stat(Path(root))

    def test_oversize_input_rejected(self):
        with temporary_directory() as root:
            p = Path(root) / "input"
            with p.open("wb") as stream:
                stream.truncate(harness.MAX_BINARY + 1)
            with self.assertRaises(ValueError):
                harness.input_stat(p)

    def test_allowed_openssl_commands_exact(self):
        root = Path("/owned")
        command = harness.openssl_commands(root)["generate"]
        self.assertEqual(command, ["/usr/bin/openssl", "genpkey", "-algorithm", "ED25519", "-out", "/owned/private.pem"])

    def test_arbitrary_process_denied(self):
        runner = harness.Runner(Path("/owned"))
        with self.assertRaises(ValueError):
            runner.run(["/bin/sh", "-c", "true"])

    def test_modified_openssl_command_denied(self):
        runner = harness.Runner(Path("/owned"))
        with self.assertRaises(ValueError):
            runner.run(harness.openssl_commands(Path("/owned"))["generate"] + ["-help"])

    def test_cli_shape_denies_arbitrary_hooks(self):
        runner = harness.Runner(Path("/owned"))
        for tail in (["--url", "https://example.invalid"], ["--version", "--db", "x"], ["upgrade", "--apply"]):
            with self.assertRaises(ValueError):
                runner.run(["/owned/frozen/dutkit"] + tail)

    def test_environment_and_bounded_fake_execution(self):
        runner = harness.Runner(Path("/owned"))
        with patch.object(harness, "bounded_process", return_value=(0, b"ok", b"")) as fake:
            self.assertEqual(runner.run(harness.openssl_commands(Path("/owned"))["generate"]), (0, b"ok", b""))
        environment = fake.call_args.kwargs["env"]
        self.assertEqual(set(environment), {"PATH", "LANG", "LC_ALL", "HOME"})
        self.assertEqual(environment["HOME"], "/owned")
        self.assertLessEqual(fake.call_args.kwargs["timeout"], 15)

    def test_manifest_exact_two_names_and_canonical_metadata(self):
        import tomllib
        data = tomllib.loads(harness.manifest("x86_64", {"dutkit": (3, "a" * 64), "dutkitd": (4, "b" * 64)}).decode())
        self.assertEqual(data["version"], "0.1.1")
        self.assertEqual(data["runtime_schema"], 3)
        self.assertEqual([a["name"] for a in data["artifacts"]], ["dutkit", "dutkitd"])

    def test_parser_rejection_is_empty_stdout_not_a_json_error(self):
        h = harness
        h.validate_rejection((2, b"", b"error: unexpected argument '--apply' found\n"), parser=True)
        h.validate_rejection((2, b'{"ok":false,"error":{"code":"INVALID_ARGUMENT"}}', b""), parser=False)
        for result, parser in (((0, b"", b""), True), ((2, b"{}", b"error"), True),
                               ((2, b"", b"error"), False), ((2, b'{"error":{"code":"OTHER"}}', b""), False)):
            with self.assertRaises(AssertionError):
                h.validate_rejection(result, parser=parser)


if __name__ == "__main__":
    unittest.main()
