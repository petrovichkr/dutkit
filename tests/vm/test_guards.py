"""Offline safety regressions; no Docker, downloads or VM execution."""
import io
import unittest
from pathlib import Path
import tempfile

import harness


def temporary_directory():
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    return tempfile.TemporaryDirectory(dir=parent)


class Guards(unittest.TestCase):
    def test_generated_transport_topology_is_explicit_same_guest_loopback_lan(self):
        import guest
        import tomllib
        topology = tomllib.loads(guest.transport_topology())
        self.assertEqual({host["id"] for host in topology["hosts"]}, {"gateway", "compute"})
        self.assertTrue(all(host["ssh_address"] == "127.0.0.1" for host in topology["hosts"]))
        route = topology["routes"][0]
        self.assertEqual((route["mode"], route["mcp_port"], route["agent_port"]),
                         ("lan", 18765, 28765))
        self.assertNotEqual(route["gateway"], route["compute"])

    def test_manual_gateway_explicitly_allows_only_the_expected_forwarded_authority(self):
        import guest
        unit = guest.manual_gateway_unit()
        self.assertIn("--allow-host 127.0.0.1:28765\n", unit)
        self.assertEqual(unit.count("--allow-host"), 1)
        self.assertNotIn("*", unit)

    def test_machine_exec_denial_accepts_channel_rejection_not_authentication_failure(self):
        import guest
        from types import SimpleNamespace
        for reason in (b"administratively prohibited", b"connect failed"):
            guest.validate_machine_exec_denial(SimpleNamespace(
                returncode=255, stdout=b"", stderr=b"channel 0: open failed: " + reason))
        for result in (SimpleNamespace(returncode=0, stdout=b"", stderr=b""),
                       SimpleNamespace(returncode=255, stdout=b"", stderr=b"Permission denied (publickey)")):
            with self.assertRaises(AssertionError):
                guest.validate_machine_exec_denial(result)

    def test_generated_file_selection_preserves_every_byte_and_rejects_ambiguity(self):
        import guest
        contents = "# actual CLI template\nExecStart=/usr/bin/ssh fixed\n"
        path = "systemd/dutkit-vmlan-compute-transport.service"
        plan = {"files": [{"path": path, "contents": contents}]}
        self.assertEqual(guest.generated_file(plan, path), contents.encode())
        for files in ([], plan["files"] * 2, [{"path": "../" + path, "contents": contents}]):
            with self.assertRaises(AssertionError):
                guest.generated_file({"files": files}, path)

    def test_transport_cleanup_targets_only_named_fixture_unit(self):
        import guest
        from unittest.mock import patch
        with patch.object(guest, "call") as execute:
            guest.stop_generated_transport()
        execute.assert_called_once_with(
            ["systemctl", "stop", "dutkit-vmlan-compute-transport.service"], expected=None)

    def test_transport_failure_report_contains_only_fixed_error_categories(self):
        import guest
        self.assertEqual(guest.transport_error_categories(
            b"PRIVATE-KEY-TEXT Permission denied account is locked"),
            ["Permission denied", "account is locked"])

    def test_forwarded_readiness_only_probes_health_and_suppresses_unknown_error_text(self):
        import guest
        from types import SimpleNamespace
        from unittest.mock import patch
        report = {}
        with patch.object(guest.time, "monotonic", side_effect=[0, 0, 16]), \
                patch.object(guest.time, "sleep"), patch.object(guest, "call", return_value=SimpleNamespace(
                    returncode=5, stdout=b'{"error":{"code":"PRIVATE"}}')) as execute:
            with self.assertRaisesRegex(RuntimeError, "readiness deadline"):
                guest.wait_forwarded(report)
        self.assertEqual(execute.call_count, 1)
        self.assertEqual(execute.call_args.args[0][-1], "health")
        self.assertIsNone(report["last_forwarded_error"])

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

    def test_redirect_only_exact_reviewed_tls_image(self):
        import urllib.request
        guard = harness.OfficialHTTPS()
        request = urllib.request.Request(harness.GUEST_URL)
        self.assertEqual(guard.redirect_request(request, None, 302, "Found", {},
                                               harness.GUEST_MIRROR_URL).full_url,
                         harness.GUEST_MIRROR_URL)
        for target in ("http://cloud.debian.org/image", "https://evil.invalid/image",
                       harness.GUEST_DIRECTORY + "arbitrary.qcow2",
                       harness.GUEST_MIRROR_URL + "?arbitrary"):
            with self.assertRaises(ValueError):
                guard.redirect_request(request, None, 302, "Found", {}, target)

    def test_container_is_bounded_and_has_no_host_access(self):
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test")
        for flag in ("--cap-drop=ALL", "--network=none", "--user=10001:10001",
                     "--memory=3g", "--memory-swap=3g", "--cpus=2", "--pids-limit=256"):
            self.assertIn(flag, args)
        for flag in ("--privileged", "--device", "--volume", "--mount", "-v", "-p",
                     "--publish", "--network=host"):
            self.assertFalse(any(arg == flag or arg.startswith(flag + "=") for arg in args))
        with self.assertRaises(ValueError):
            harness.container_command("foreign", "sha256:test")

    def test_actual_docker_inspection_rejects_host_access_or_weakened_limits(self):
        import copy
        good = {"Config": {"User": "10001:10001"}, "Mounts": [], "HostConfig": {
            "NetworkMode": "none", "IpcMode": "private", "CgroupnsMode": "private",
            "CapDrop": ["ALL"], "SecurityOpt": ["no-new-privileges"],
            "Memory": 3 * 1024 ** 3, "MemorySwap": 3 * 1024 ** 3,
            "NanoCpus": 2_000_000_000, "PidsLimit": 256}}
        self.assertTrue(harness.isolated_container(good))
        for field, value in (("Devices", [{"PathOnHost": "/dev/kvm"}]), ("Privileged", True),
                             ("Binds", ["/home:/host"]), ("NetworkMode", "host"),
                             ("PortBindings", {"22/tcp": [{"HostPort": "2222"}]}),
                             ("CapDrop", []), ("Memory", 0), ("MemorySwap", -1),
                             ("NanoCpus", 0), ("PidsLimit", -1), ("IpcMode", "host"),
                             ("SecurityOpt", ["no-new-privileges", "seccomp=unconfined"])):
            record = copy.deepcopy(good)
            record["HostConfig"][field] = value
            self.assertFalse(harness.isolated_container(record), field)

    def test_qemu_only_tcg_and_restricted_network(self):
        args = harness.qemu_command()
        self.assertEqual(args[args.index("-accel") + 1], "tcg")
        self.assertEqual(args[args.index("-cpu") + 1], "max")
        self.assertIn("rng-builtin,id=rng0", args)
        self.assertIn("user,id=net0,restrict=on,hostfwd=tcp:127.0.0.1:2222-:22", args)
        self.assertIn("-nodefaults", args)
        self.assertEqual(args[args.index("-debugcon") + 1], "file:/fixture/firmware.log")
        self.assertIn("isa-debugcon.iobase=0x402", args)
        self.assertEqual(args[args.index("-monitor") + 1],
                         "unix:/fixture/monitor.sock,server=on,wait=off")
        self.assertNotIn("-enable-kvm", args)
        self.assertFalse(any("/dev/" in arg for arg in args))

    def test_headless_bios_boot_still_provides_emulated_vga_for_bootloader(self):
        args = harness.qemu_command()
        self.assertIn("VGA", [args[index + 1] for index, value in enumerate(args[:-1])
                              if value == "-device"])
        self.assertEqual(args[args.index("-display") + 1], "none")
        self.assertIn("-nodefaults", args)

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

    def test_guest_script_refuses_unmarked_host_before_any_cleanup(self):
        import guest
        with temporary_directory() as directory:
            marker = Path(directory) / "marker"
            with self.assertRaises((ValueError, FileNotFoundError)):
                guest.require_guest("a" * 32, marker)
            marker.write_text("b" * 32)
            with self.assertRaises(ValueError):
                guest.require_guest("a" * 32, marker)
            guest.require_guest("b" * 32, marker)

    def test_guest_identity_does_not_require_systemd_launcher_on_path(self):
        import guest
        import json
        from contextlib import redirect_stdout
        from types import SimpleNamespace
        from unittest.mock import patch
        def commands(args, **kwargs):
            if args == ["uname", "-srmo"]:
                return SimpleNamespace(stdout=b"Linux fixture\n")
            if args == ["systemctl", "--version"]:
                return SimpleNamespace(stdout=b"systemd 257\n+fixture\n")
            if args == ["systemd", "--version"]:
                raise FileNotFoundError("no launcher on PATH")
            raise guest.CommandFailure(args[0], 99)  # Stop before fixture mutations.
        output = io.StringIO()
        with patch.object(guest, "require_guest"), patch.object(guest.os, "umask"), \
                patch.object(Path, "read_text", side_effect=["13.2", "systemd"]), \
                patch.object(guest, "call", side_effect=commands), redirect_stdout(output):
            guest.main()
        report = json.loads(output.getvalue())
        self.assertIn("actual-Debian13-systemd-PID1", report["checks"])
        self.assertEqual(report["systemd"], "systemd 257")

    def test_guest_entrypoint_never_runs_commands_or_cleanup_after_marker_rejection(self):
        import guest
        from unittest.mock import patch
        with patch.object(guest, "require_guest", side_effect=ValueError), \
                patch.object(guest, "call") as execute:
            with self.assertRaises(ValueError):
                guest.main()
            execute.assert_not_called()

    def test_source_transfer_is_an_explicit_allowlist(self):
        self.assertEqual(set(harness.SOURCE_FILES), {
            "Dockerfile", "harness.py", "guest.py", "image_source.py", "lab.toml"})

    def test_baseline_debug_status_prose_is_not_gateway_status_support(self):
        import guest
        self.assertFalse(guest.command_supported("  debug     Read status\nDebug status is mock", "status"))
        self.assertTrue(guest.command_supported("  status    Read gateway state\n", "status"))

    def test_failure_diagnostics_read_only_bounded_tail(self):
        with temporary_directory() as directory:
            path = Path(directory) / "serial"
            path.write_bytes(b"not-exported" * 1000 + b"tail")
            self.assertEqual(harness.tail_bytes(path, 4), b"tail")

    def test_boot_diagnostics_export_only_fixed_firmware_and_grub_markers(self):
        import json
        report = harness.boot_markers(b"PRIVATE error: no suitable video mode found.\n"
                                      b"Booting in blind mode", b"SeaBIOS Booting from Hard Disk")
        self.assertTrue(report["no suitable video mode"])
        self.assertTrue(report["Booting in blind mode"])
        self.assertTrue(report["Booting from Hard Disk"])
        self.assertNotIn("PRIVATE", json.dumps(report))

    def test_monitor_diagnostics_never_export_general_registers_or_raw_text(self):
        report = harness.parse_monitor(b"VM status: running\nRAX=deadbeef PRIVATE\n"
                                       b"RIP=000000000000fff0\nCS =f000 000f0000")
        self.assertEqual(report, {"status": "running", "instruction_pointer": "000000000000fff0",
                                  "code_segment": "f000"})

    def test_monitor_uses_only_two_fixed_read_only_commands_on_private_unix_socket(self):
        from unittest.mock import MagicMock, call, patch
        monitor = MagicMock()
        monitor.recv.side_effect = [b"(qemu)", b"VM status: running\n(qemu)",
                                    b"RIP=000000000000fff0\nCS =f000\n(qemu)"]
        with patch.object(harness.socket, "socket") as factory:
            factory.return_value.__enter__.return_value = monitor
            self.assertEqual(harness.monitor_diagnostics()["status"], "running")
        factory.assert_called_once_with(harness.socket.AF_UNIX)
        monitor.connect.assert_called_once_with("/fixture/monitor.sock")
        self.assertEqual(monitor.sendall.call_args_list,
                         [call(b"info status\n"), call(b"info registers\n")])
        self.assertTrue(all(call.args[0] <= 4096 for call in monitor.recv.call_args_list))

    def test_monitor_without_prompt_is_still_byte_bounded(self):
        from unittest.mock import MagicMock, patch
        monitor = MagicMock()
        monitor.recv.return_value = b"x" * 4096
        with patch.object(harness.socket, "socket") as factory:
            factory.return_value.__enter__.return_value = monitor
            self.assertEqual(harness.monitor_diagnostics(), {})
        # Greeting + two responses, each at most 32 KiB, even without prompts.
        self.assertEqual(monitor.recv.call_count, 24)

    def test_expired_download_deadline_stops_before_writing(self):
        output = io.BytesIO()
        with self.assertRaises(ValueError):
            harness.copy_checked(io.BytesIO(b"fixture"), output, "0" * 128, 100, deadline=-1)
        self.assertEqual(output.getvalue(), b"")

    def test_archive_has_only_explicit_payload_with_private_uid_and_mode(self):
        import tarfile
        with temporary_directory() as directory:
            directory = Path(directory)
            source = directory / "frozen"
            source.write_bytes(b"not-a-secret-test-binary")
            payload = directory / "payload.tar"
            harness.archive_files(payload, [("fixture/dutkit", source, 0o700)])
            with tarfile.open(payload) as archive:
                self.assertEqual(archive.getnames(), ["fixture/dutkit"])
                member = archive.getmembers()[0]
                self.assertEqual((member.uid, member.gid, member.mode), (10001, 10001, 0o700))

    def test_offline_temporary_directory_falls_back_without_creating_shared_parent(self):
        from unittest.mock import patch
        with patch.object(Path, "is_dir", return_value=False), \
                patch.object(tempfile, "TemporaryDirectory") as factory:
            temporary_directory()
            factory.assert_called_once_with(dir=None)

    def test_tool_failure_reports_only_fixed_categories_not_private_stderr(self):
        import json
        from types import SimpleNamespace
        result = SimpleNamespace(returncode=255, stderr=b"PRIVATE-FIXTURE-CONTENT: No user exists")
        details = harness.ToolFailure("ssh-keygen", result).details
        self.assertEqual(details["known_errors"], ["No user exists"])
        self.assertNotIn("PRIVATE-FIXTURE-CONTENT", json.dumps(details))

    def test_slow_boot_ssh_probe_timeout_is_read_only_until_overall_deadline(self):
        import subprocess
        from types import SimpleNamespace
        from unittest.mock import Mock, patch
        report = {}
        with patch.object(harness.subprocess, "run", side_effect=[
                subprocess.TimeoutExpired("ssh", 8), SimpleNamespace(returncode=0, stderr=b"")]) as probe, \
                patch.object(harness.time, "sleep"):
            harness.wait_for_guest(Mock(poll=Mock(return_value=None)), report)
        self.assertEqual(probe.call_count, 2)
        self.assertEqual(report["last_ssh_exit_code"], 0)
        self.assertTrue(all(call.args[0][-1] == "test -f /var/lib/cloud/instance/boot-finished"
                            for call in probe.call_args_list))

    def test_read_only_probe_timeouts_never_extend_the_180_second_boot_budget(self):
        import subprocess
        from unittest.mock import Mock, patch
        with patch.object(harness.time, "monotonic", side_effect=[0, 0, 0, 181, 181]), \
                patch.object(harness.time, "sleep"), \
                patch.object(harness.subprocess, "run", side_effect=subprocess.TimeoutExpired("ssh", 8)) as probe:
            with self.assertRaisesRegex(RuntimeError, "180 seconds"):
                harness.wait_for_guest(Mock(poll=Mock(return_value=None)), {})
        self.assertEqual(probe.call_count, 1)

    def test_tools_image_provides_passwd_entry_for_unprivileged_openssh(self):
        dockerfile = (Path(__file__).parent / "Dockerfile").read_text()
        self.assertIn("useradd --uid 10001 --gid 10001", dockerfile)
        self.assertIn("USER 10001:10001", dockerfile)

    def test_internal_runner_refuses_host_before_any_key_or_vm_creation(self):
        from unittest.mock import patch
        with patch.object(harness, "require_container", side_effect=RuntimeError), \
                patch.object(harness, "run") as execute:
            with self.assertRaises(RuntimeError):
                harness.inside()
            execute.assert_not_called()

    def test_guest_local_doctor_never_promotes_missing_package_or_unit_to_health(self):
        import guest
        data = {"scope": "local_machine", "operational_health_verified": False, "checks": [
            {"id": name, "status": "pass"} for name in (
                "target_os", "ssh_version", "systemd_version", "package_openssh_client",
                "package_openssh_server", "package_systemd")] + [
                    {"id": "package_tmux", "status": "fail"},
                    {"id": "local_service", "status": "warn"}]}
        self.assertEqual(guest.validate_local_doctor(data)["package_tmux"], "fail")
        data["operational_health_verified"] = True
        with self.assertRaises(AssertionError):
            guest.validate_local_doctor(data)


if __name__ == "__main__":
    unittest.main()
