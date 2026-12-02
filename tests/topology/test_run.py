"""Safety gates run without Docker or product builds."""
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from unittest.mock import Mock
import importlib.util
from types import SimpleNamespace

import run
import peer


class Safety(unittest.TestCase):
    def test_base_requires_exact_debian_digest(self):
        good = "debian:13-slim@sha256:" + "a" * 64
        self.assertEqual(run.base_image(good), good)
        for bad in ["debian:13-slim", "ubuntu@sha256:" + "a" * 64, good + "\n"]:
            with self.assertRaises(ValueError):
                run.base_image(bad)

    def test_context_is_explicit_source_only(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "Dockerfile").write_text("FROM scratch\n")
            (root / "peer.py").write_text("pass\n")
            (root / "secret.token").write_text("never copy")
            context = run.build_context(root)
            with tarfile.open(fileobj=io.BytesIO(context)) as archive:
                self.assertEqual(archive.getnames(), ["Dockerfile"])

    def test_context_rejects_symlink(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "secret").write_text("private")
            (root / "Dockerfile").symlink_to(root / "secret")
            with self.assertRaises(ValueError):
                run.build_context(root)

    def test_runtime_never_exposes_host_resources(self):
        command = run.create_command("dutkit-topology-" + "a" * 32 + "-compute", "image", "net")
        self.assertIn("--pull=never", command)
        self.assertIn("org.dutkit.test=topology", command)
        for forbidden in ["--privileged", "--publish", "-p", "--volume", "-v", "--device", "--network=host"]:
            self.assertNotIn(forbidden, command)
        self.assertNotIn("NET_ADMIN", command)

    def test_cleanup_refuses_unowned_names(self):
        with self.assertRaises(ValueError):
            run.owned_name("someone-elses-container")

    def test_ssh_is_fail_closed_and_no_retry(self):
        args = run.ssh("machine", "gateway")
        for required in ["StrictHostKeyChecking=yes", "ConnectionAttempts=1", "BatchMode=yes",
                         "ExitOnForwardFailure=yes", "IdentitiesOnly=yes", "UserKnownHostsFile=/fixture/known_hosts"]:
            self.assertIn(required, args)

    def test_failure_is_not_retried(self):
        import subprocess
        failed = subprocess.CompletedProcess(["fixture"], 7, b"", b"private-output")
        with patch.object(run.subprocess, "run", return_value=failed) as invoked:
            with self.assertRaisesRegex(RuntimeError, "exit 7"):
                run.command(["fixture"])
            invoked.assert_called_once()
            self.assertEqual(invoked.call_args.kwargs["timeout"], 30)

    def test_cleanup_only_created_resources_in_reverse_order(self):
        lab = run.Lab("image")
        lab.containers = {role: lab.prefix + "-" + role for role in ("compute", "gateway")}
        lab.network = lab.prefix + "-lan"
        with patch.object(run, "command", return_value=type("Result", (), {"returncode": 0})()) as invoked:
            lab.close()
        self.assertEqual([call.args[0][-1] for call in invoked.call_args_list], [
            lab.containers["gateway"], lab.containers["compute"], lab.network])

    def test_source_snapshot_topology_allowlist_is_narrow(self):
        spec = importlib.util.spec_from_file_location("docker_verify", run.ROOT / "tests/docker/verify.py")
        verify = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(verify)
        for path in ("tests/topology/run.py", "tests/topology/peer.py", "tests/topology/Dockerfile"):
            self.assertTrue(verify.allowed(path), path)
        for path in ("tests/topology/token", "tests/topology/credentials.json", "tests/topology/topology.toml",
                     "tests/topology/.ssh/key.py", "tests/topology/__pycache__/x.py", "tests/topology/../token.py"):
            self.assertFalse(verify.allowed(path), path)

    def test_private_fixture_mode(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "fixture"
            run.private(path, "private-value")
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    def test_negative_ssh_server_profile(self):
        config = run.sshd_config(machine=True)
        for entry in ("MaxSessions 0", "AllowTcpForwarding local", "PermitOpen 127.0.0.1:8765",
                      "PermitListen none", "PermitTTY no", "AllowAgentForwarding no", "PermitTunnel no"):
            self.assertIn(entry + "\n", config)

    def test_provisioned_ancestors_are_readable_but_not_writable(self):
        # Regression: 0711 allowed path traversal but failed the product's
        # descriptor-based O_RDONLY|DIRECTORY protected-file checks.
        def fake_key(path):
            path.with_suffix(".pub").write_text("ssh-ed25519 fixture-public\n")
        with tempfile.TemporaryDirectory() as temporary, patch.object(run, "generate_key", side_effect=fake_key):
            lab = Mock()
            run.provision(lab, Path(temporary), SimpleNamespace(dutkit=Path("dutkit"), dutkitd=Path("dutkitd")))
            ancestor_modes = [call.args[1][1] for call in lab.exec.call_args_list
                              if call.args[1][:1] == ["chmod"] and call.args[1][-1] == "/fixture"]
            self.assertTrue(ancestor_modes)
            self.assertEqual(set(ancestor_modes), {"755"})
            for role in ("compute", "gateway"):
                lab.exec.assert_any_call(role, ["chown", "0:0", "/fixture/host", "/fixture/authorized_keys", "/fixture/sshd_config"])

    def test_failure_diagnostics_redact_credential_reflection(self):
        import subprocess
        failed = subprocess.CompletedProcess(["fixture"], 7, b"", ("Bearer " + "a" * 64).encode())
        with patch.object(run.subprocess, "run", return_value=failed):
            with self.assertRaises(RuntimeError) as raised:
                run.command(["fixture"])
            self.assertNotIn("a" * 64, str(raised.exception))

    def test_protocol_requires_successful_domain_envelope(self):
        self.assertEqual(peer.envelope({"ok": True, "data": {"backend": "mock"}}), {"backend": "mock"})
        for value in ({"result": {}}, {"ok": False, "data": {}}, {"ok": True}, []):
            with self.assertRaises(RuntimeError):
                peer.envelope(value)

    def test_sse_priming_events_are_not_json_responses(self):
        raw = b'event: message\r\ndata: \r\n\r\nevent: message\r\ndata: {"jsonrpc":"2.0", "id":1,"result":{}}\r\n\r\n'
        self.assertEqual(peer.response_json(raw)["id"], 1)
        self.assertEqual(peer.response_json(b'{"id":2}')["id"], 2)
        for raw in (b'data: \n\n', b'data: {"id":1}\n\ndata: {"id":2}\n\n'):
            with self.assertRaises(RuntimeError):
                peer.response_json(raw)


if __name__ == "__main__":
    unittest.main()
