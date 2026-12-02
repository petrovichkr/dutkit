"""Offline safety regressions; no Docker, downloads or VM execution."""
import io
import unittest

import harness


class Guards(unittest.TestCase):
    def test_only_exact_pinned_base(self):
        self.assertEqual(harness.validate_base(harness.BASE), harness.BASE)
        for value in ("debian:13-slim", "ubuntu:latest", harness.BASE + "x"):
            with self.assertRaises(ValueError):
                harness.validate_base(value)

    def test_no_arbitrary_guest_source(self):
        self.assertTrue(harness.GUEST_URL.startswith(
            "https://cloud.debian.org/images/cloud/trixie/20261130-2678/"))
        self.assertEqual(len(harness.GUEST_SHA512), 128)

    def test_download_size_and_digest_fail_closed(self):
        import hashlib
        digest = hashlib.sha512(b"fixture").hexdigest()
        sink = io.BytesIO()
        self.assertEqual(harness.copy_checked(io.BytesIO(b"fixture"), sink, digest, 7), 7)
        with self.assertRaises(ValueError):
            harness.copy_checked(io.BytesIO(b"fixture!"), io.BytesIO(), digest, 7)
        with self.assertRaises(ValueError):
            harness.copy_checked(io.BytesIO(b"bad"), io.BytesIO(), digest, 7)

    def test_container_is_bounded_and_has_no_host_access(self):
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test")
        for flag in ("--cap-drop=ALL", "--network=none", "--user=10001:10001",
                     "--memory=3g", "--cpus=2", "--pids-limit=256"):
            self.assertIn(flag, args)
        for flag in ("--privileged", "--device", "--volume", "--mount", "-v", "-p",
                     "--publish", "--network=host"):
            self.assertNotIn(flag, args)
        with self.assertRaises(ValueError):
            harness.container_command("foreign", "sha256:test")

    def test_qemu_only_tcg_and_restricted_network(self):
        args = harness.qemu_command()
        self.assertEqual(args[args.index("-accel") + 1], "tcg")
        self.assertIn("user,id=net0,restrict=on,hostfwd=tcp:127.0.0.1:2222-:22", args)
        self.assertIn("-nodefaults", args)
        self.assertNotIn("-enable-kvm", args)
        self.assertFalse(any("/dev/" in arg for arg in args))

    def test_cleanup_requires_exact_task_label(self):
        name = "dutkit-vm-" + "a" * 32
        good = {"Name": "/" + name, "Config": {"Labels": {
            "org.dutkit.test": "vm", "org.dutkit.test.uuid": "a" * 32}}}
        self.assertTrue(harness.owned_container(good, name))
        good["Config"]["Labels"]["org.dutkit.test"] = "foreign"
        self.assertFalse(harness.owned_container(good, name))

    def test_ssh_is_pinned_and_noninteractive(self):
        args = harness.ssh_command()
        self.assertIn("StrictHostKeyChecking=yes", args)
        self.assertIn("UserKnownHostsFile=/fixture/known_hosts", args)
        self.assertIn("IdentitiesOnly=yes", args)
        self.assertIn("BatchMode=yes", args)
        self.assertIn("-F", args)
        self.assertNotIn("accept-new", " ".join(args))


if __name__ == "__main__":
    unittest.main()
