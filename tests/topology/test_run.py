"""Safety gates run without Docker or product builds."""
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

import run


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


if __name__ == "__main__":
    unittest.main()
