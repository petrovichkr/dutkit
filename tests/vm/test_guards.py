"""Offline safety regressions; no Docker, downloads or VM execution."""
import io
import unittest
from pathlib import Path
import tempfile

import harness


def temporary_directory():
    parent = "/tmp/opencode" if Path("/tmp/opencode").is_dir() else None
    return tempfile.TemporaryDirectory(dir=parent)


def component_log_fixture():
    import guest
    return {"scope": "local_transport_journal_metadata", "component": "transport",
            "local_machine_only": True, "remote_host_verified": False,
            "installed_ownership_verified": False, "os_journal_permissions_used": True,
            "raw_messages_included": False, "services_changed": False, "untrusted": True,
            "no_transport_units": False, "units": [guest.TRANSPORT_UNIT], "limit": 20,
            "entries": [{"unit": guest.TRANSPORT_UNIT, "realtime_us": 1,
                         "priority": 6, "event": "unit_started"}],
            "visible_entries_only": True, "history_complete": False, "diagnostics_suppressed": False}


class Guards(unittest.TestCase):
    def test_setup_approval_uses_only_the_digest_in_the_displayed_terminal_plan(self):
        import guest
        import json
        digest = "a" * 64
        display = json.dumps({"data": {"plan_digest": digest}}).encode() + b"\r\n"
        self.assertIsNone(guest.displayed_setup_digest(display))
        prompt = b"Type the exact 64-character plan_digest to approve, or anything else to reject:\r\n"
        self.assertEqual(guest.displayed_setup_digest(display + prompt), digest)
        self.assertEqual(guest.displayed_setup_digest(json.dumps(
            {"plan_digest": digest}).encode() + b"\r\n" + prompt), digest)
        with self.assertRaises(ValueError):
            guest.displayed_setup_digest(display + json.dumps(
                {"data": {"plan_digest": "b" * 64}}).encode() + b"\r\n" + prompt)

    def test_local_setup_arguments_are_compute_scoped_and_never_approve_via_argv(self):
        import guest
        path = Path("/root/private/transport.toml")
        self.assertEqual(guest.local_setup_arguments(path, "plan"), [
            "/fixture/dutkit", "--output", "json", "setup", "--plan", "--local",
            "--topology", str(path), "--host", "compute"])
        apply = guest.local_setup_arguments(path, "apply", start=True)
        self.assertIn("--apply", apply)
        self.assertIn("--start", apply)
        self.assertNotIn("--local", apply)
        self.assertNotIn("--yes", apply)
        with self.assertRaises(ValueError):
            guest.local_setup_arguments(path, "plan", start=True)

    def test_product_setup_detection_requires_actual_apply_and_local_option_lines(self):
        import guest
        self.assertFalse(guest.os_setup_supported("Review only; setup --apply --local is not implemented"))
        self.assertFalse(guest.os_setup_supported("      --apply  Apply\n"))
        self.assertTrue(guest.os_setup_supported("      --apply  Apply\n      --local  Local preview\n"))

    def test_product_os_review_is_narrow_metadata_and_never_approves_enable_or_stop(self):
        import guest
        import hashlib
        data = {"scope": "local_compute_lan_os_setup", "eligible": True, "application_available": True,
                "applied": False, "schema": 1, "unit": guest.TRANSPORT_UNIT,
                "unit_root": "/etc/systemd/system", "state_root": "/var/lib/dutkit-os-setup",
                "unit_sha256": hashlib.sha256(b"unit").hexdigest(), "plan_digest": "a" * 64,
                "actions": ["install_unit", "daemon_reload"], "start_requested": False,
                "noop": False, "enable_on_boot": False, "prerequisites_verified": True,
                "api_mcp_hardware_health_verified": False}
        guest.validate_os_setup_review(data, b"unit")
        for action in ("enable", "stop", "restart", "install_package"):
            bad = dict(data, actions=[action])
            with self.assertRaises(AssertionError):
                guest.validate_os_setup_review(bad, b"unit")
        with self.assertRaises(AssertionError):
            guest.validate_os_setup_review(dict(data, actions=["start"]), b"unit")
        with self.assertRaises(AssertionError):
            guest.validate_os_setup_review(dict(data, api_mcp_hardware_health_verified=True), b"unit")

    def test_fixture_package_installer_refuses_developer_host_before_any_command(self):
        import guest
        from unittest.mock import patch
        with patch.object(guest, "require_guest", side_effect=ValueError), patch.object(guest, "call") as execute:
            with self.assertRaises(ValueError):
                guest.install_fixture_packages({})
        execute.assert_not_called()

    def test_product_setup_scenario_refuses_developer_host_before_any_command(self):
        import guest
        from unittest.mock import patch
        with patch.object(guest, "require_guest", side_effect=ValueError), patch.object(guest, "call") as execute:
            with self.assertRaises(ValueError):
                guest.product_os_setup({}, Path("/absent"), b"fixture", Path("/absent"))
        execute.assert_not_called()

    def test_setup_pty_approval_has_real_input_and_stderr_ttys_and_no_mutation_retry(self):
        import guest
        import sys
        script = ("import os,json,sys; "
                  "assert os.isatty(0) and os.isatty(2); "
                  "d='c'*64; print(json.dumps({'data':{'plan_digest':d}}),file=sys.stderr); "
                  "print('Type the exact 64-character plan_digest to approve, or anything else to reject:',"
                  "file=sys.stderr,flush=True); "
                  "answer=sys.stdin.readline(); print(json.dumps({'approved':answer==d+'\\n'})); "
                  "sys.exit(0 if answer==d+'\\n' else 7)")
        result = guest.setup_pty([sys.executable, "-c", script], approve=True)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout.strip(), b'{"approved": true}')
        self.assertTrue(result.approval_sent)
        declined = guest.setup_pty([sys.executable, "-c", script], approve=False)
        self.assertEqual(declined.returncode, 7)
        self.assertFalse(declined.approval_sent)

    def test_setup_pty_missing_prompt_and_output_flood_stop_without_approval_or_retry(self):
        import guest
        import sys
        with self.assertRaisesRegex(RuntimeError, "deadline.*not replayed"):
            guest.setup_pty([sys.executable, "-c", "input()"], approve=True, timeout=0.1)
        with self.assertRaisesRegex(RuntimeError, "output exceeded.*not replayed"):
            guest.setup_pty([sys.executable, "-c", "import os; os.write(2,b'x'*100000); input()"], approve=True)

    def test_fixture_packages_download_dependency_closure_without_host_install(self):
        dockerfile = (Path(__file__).parent / "Dockerfile").read_text()
        self.assertIn("Dir::State::status=/dev/null", dockerfile)
        self.assertIn("--download-only", dockerfile)
        self.assertIn("install tmux", dockerfile)

    def test_fixture_package_payload_has_only_reviewed_bounded_debian_prefixes(self):
        import os
        import guest
        self.assertEqual(harness.FIXTURE_PACKAGE_NAMES, guest.FIXTURE_PACKAGE_NAMES)
        with temporary_directory() as directory:
            root = Path(directory)
            for name in harness.FIXTURE_PACKAGE_NAMES:
                path = root / (name + "_1.0_amd64.deb")
                path.write_bytes(b"synthetic-deb-fixture")
                path.chmod(0o600)
            self.assertEqual(len(harness.fixture_package_files(root)), 10)
            private = root / "private.pem"
            private.write_bytes(b"must-not-be-read-or-transferred")
            with self.assertRaises(ValueError):
                harness.fixture_package_files(root)
            private.unlink()
            package = next(root.iterdir())
            alternate = root / "hardlink"
            os.link(package, alternate)
            with self.assertRaises(ValueError):
                harness.fixture_package_files(root)
            alternate.unlink()
            package.unlink()
            package.symlink_to(root / "absent")
            with self.assertRaises(ValueError):
                harness.fixture_package_files(root)

    def test_component_logs_calls_only_exact_local_product_command(self):
        import guest
        import json
        from types import SimpleNamespace
        from unittest.mock import patch
        with patch.object(guest, "call", return_value=SimpleNamespace(
                stdout=json.dumps({"ok": True, "data": component_log_fixture()}).encode())) as execute:
            data = guest.query_component_logs(Path("/root/private/transport.toml"))
        self.assertEqual(data["scope"], "local_transport_journal_metadata")
        execute.assert_called_once_with([
            "/fixture/dutkit", "--output", "json", "logs", "--component", "transport",
            "--topology", "/root/private/transport.toml", "--host", "compute", "--limit", "20"], user=False)

    def test_component_logs_metadata_projection_never_exports_messages_or_private_fields(self):
        import guest
        import copy
        data = component_log_fixture()
        summary = guest.validate_component_logs(data)
        self.assertEqual(summary["entry_count"], 1)
        self.assertEqual(summary["events"], ["unit_started"])
        for key in ("MESSAGE", "__CURSOR", "_BOOT_ID", "_HOSTNAME", "_PID", "_UID", "path"):
            bad = copy.deepcopy(data)
            bad["entries"][0][key] = "Bearer SYNTHETIC-UART-SECRET\u001b[31m"
            with self.assertRaises(AssertionError):
                guest.validate_component_logs(bad)
        for key in ("MESSAGE", "journal", "private_path"):
            bad = copy.deepcopy(data)
            bad[key] = "DutKit SSH transport"
            with self.assertRaises(AssertionError):
                guest.validate_component_logs(bad)

    def test_component_logs_rejects_foreign_units_unbounded_entries_and_false_health_claims(self):
        import guest
        import copy
        for field, value in (("unit", "dutkit-fixture.service"), ("event", "Bearer PRIVATE"),
                             ("priority", 8), ("priority", True), ("realtime_us", -1),
                             ("realtime_us", True)):
            bad = component_log_fixture()
            bad["entries"][0][field] = value
            with self.assertRaises(AssertionError):
                guest.validate_component_logs(bad)
        for field, value in (("history_complete", True), ("raw_messages_included", True),
                             ("services_changed", True), ("installed_ownership_verified", True),
                             ("remote_host_verified", True), ("units", ["foreign.service"])):
            bad = component_log_fixture()
            bad[field] = value
            with self.assertRaises(AssertionError):
                guest.validate_component_logs(bad)
        bad = component_log_fixture()
        bad["entries"] = copy.deepcopy(bad["entries"] * 21)
        with self.assertRaises(AssertionError):
            guest.validate_component_logs(bad)

    def test_component_logs_empty_os_view_never_becomes_complete_history(self):
        import guest
        data = component_log_fixture()
        data["entries"] = []
        data["diagnostics_suppressed"] = True
        summary = guest.validate_component_logs(data)
        self.assertEqual(summary["entry_count"], 0)
        self.assertIs(summary["history_complete"], False)

    def test_component_logs_state_snapshot_uses_only_read_only_service_and_listener_probes(self):
        import guest
        from types import SimpleNamespace
        from unittest.mock import patch
        def result(args, **kwargs):
            if args[0] == "systemctl":
                return SimpleNamespace(stdout=b"ActiveState=inactive\nSubState=dead\nMainPID=0\n")
            return SimpleNamespace(stdout=b"")
        with patch.object(guest, "call", side_effect=result) as execute:
            guest.component_logs_state()
        for call in execute.call_args_list:
            args = call.args[0]
            self.assertTrue(args[:2] == ["systemctl", "show"] or args[:2] == ["ss", "-H"])
            self.assertNotIn("sudo", args)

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

    def test_product_setup_fixture_selects_only_compute_without_probing_other_roles(self):
        import guest
        import tomllib
        topology = tomllib.loads(guest.transport_topology(compute_only=True))
        compute = next(host for host in topology["hosts"] if host["id"] == "compute")
        self.assertEqual(compute["roles"], ["compute"])
        self.assertEqual(topology["routes"][0]["mode"], "lan")
        self.assertEqual(topology["routes"][0]["workstation"], "workstation")
        self.assertEqual(topology["routes"][0]["machine_access"], "compute-transport")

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

    def test_product_setup_requirement_never_silently_accepts_manual_fallback(self):
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test",
                                         require_os_setup=True, require_os_uninstall=True)
        self.assertIn("--env=DUTKIT_VM_REQUIRE_OS_SETUP=1", args)
        self.assertIn("--env=DUTKIT_VM_REQUIRE_OS_UNINSTALL=1", args)
        for flag in ("--network=none", "--cap-drop=ALL", "--user=10001:10001", "--memory=3g"):
            self.assertIn(flag, args)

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

    def test_three_guest_lan_uses_only_container_loopback_hub_sockets(self):
        import lan
        from lan_guest import LAN

        self.assertEqual(lan.HOSTS, {"gateway": 2222, "compute": 2223, "workstation": 2224})
        for role, port in lan.HOSTS.items():
            args = harness.qemu_command(f"/fixture/{role}", port) + lan.lan_network(role)
            self.assertIn(f"user,id=net0,restrict=on,hostfwd=tcp:127.0.0.1:{port}-:22", args)
            self.assertIn(f"virtio-net-pci,netdev=lan,mac={LAN[role][1]}", args)
            self.assertIn(f"file=/fixture/{role}/overlay.qcow2,if=none,id=os,format=qcow2", args)
            self.assertFalse(any("/dev/" in arg for arg in args))
        self.assertEqual(lan.lan_network("gateway"), [
            "-netdev", "hubport,id=lan,hubid=0",
            "-netdev", "socket,id=socket_compute,listen=127.0.0.1:19020",
            "-netdev", "hubport,id=hub_compute,hubid=0,netdev=socket_compute",
            "-netdev", "socket,id=socket_workstation,listen=127.0.0.1:19030",
            "-netdev", "hubport,id=hub_workstation,hubid=0,netdev=socket_workstation",
            "-device", "virtio-net-pci,netdev=lan,mac=52:54:00:da:00:10",
        ])
        for role, port in (("compute", 19020), ("workstation", 19030)):
            self.assertEqual(lan.lan_network(role)[:2], ["-netdev", f"socket,id=lan,connect=127.0.0.1:{port}"])
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test", lan=True)
        self.assertIn("--network=none", args)
        self.assertEqual(args[-1], "--inside-lan")

    def test_nat_01_uses_private_links_without_a_shared_ethernet_hub(self):
        import nat
        import nat_guest
        import tomllib

        self.assertEqual({role: nat.HOSTS[role] for role in ("bastion", *nat_guest.private_links("nat01"))},
                         {"bastion": 2224, "gateway": 2222, "compute": 2223})
        self.assertEqual(nat.nat_network("bastion"), [
            "-netdev", "socket,id=link_gateway,listen=127.0.0.1:19120",
            "-device", "virtio-net-pci,netdev=link_gateway,mac=52:54:00:da:01:01",
            "-netdev", "socket,id=link_compute,listen=127.0.0.1:19130",
            "-device", "virtio-net-pci,netdev=link_compute,mac=52:54:00:da:02:01",
        ])
        for role in ("gateway", "compute"):
            port = nat.PORTS[role]
            self.assertIn(f"socket,id=private,connect=127.0.0.1:{port}", nat.nat_network(role))
        route, = tomllib.loads(nat_guest.topology())["routes"]
        self.assertEqual((route["mode"], route["gateway"], route["workstation"], route["compute"], route["bastion"]),
                         ("nat", "gateway", "gateway", "compute", "bastion"))
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test", nat="nat01")
        self.assertIn("--network=none", args)
        self.assertIn("--cap-drop=ALL", args)
        self.assertEqual(args[-2:], ["--inside-nat", "nat01"])

    def test_nat_02_uses_local_workstation_and_no_engineer_or_jump_keys(self):
        import nat_guest
        import tomllib

        topology = tomllib.loads(nat_guest.topology("nat02"))
        route, = topology["routes"]
        self.assertEqual((route["mode"], route["gateway"], route["workstation"], route["compute"], route["bastion"]),
                         ("nat", "gateway", "compute", "compute", "bastion"))
        self.assertNotIn("jump_access", route)
        self.assertNotIn("engineer_access", route)
        self.assertEqual({entry["id"] for entry in topology["ssh_access"]},
                         {"gateway-bastion", "compute-bastion"})
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test", nat="nat02")
        self.assertIn("--network=none", args)
        self.assertEqual(args[-2:], ["--inside-nat", "nat02"])
        with self.assertRaises(ValueError):
            harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test", nat="foreign")

    def test_nat_03_adds_a_separate_workstation_link_and_keys(self):
        import nat
        import nat_guest
        import tomllib

        topology = tomllib.loads(nat_guest.topology("nat03"))
        self.assertEqual({host["id"]: host["roles"] for host in topology["hosts"]},
                         {role: [role] for role in ("gateway", "compute", "bastion", "workstation")})
        accesses = {entry["id"]: entry["initiator"] for entry in topology["ssh_access"]}
        self.assertEqual(accesses["engineer-compute"], "workstation")
        self.assertEqual(accesses["workstation-bastion"], "workstation")
        link = "socket,id=link_workstation,listen=127.0.0.1:19140"
        self.assertIn(link, nat.nat_network("bastion", "nat03"))
        self.assertNotIn(link, nat.nat_network("bastion", "nat02"))
        self.assertIn("socket,id=private,connect=127.0.0.1:19140", nat.nat_network("workstation", "nat03"))
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test", nat="nat03")
        self.assertIn("--network=none", args)
        self.assertIn("--memory=5g", args)
        self.assertIn("--memory-swap=5g", args)
        self.assertEqual(args[-2:], ["--inside-nat", "nat03"])

    def test_coloc_01_has_no_separate_gateway_link_or_machine_identity(self):
        import nat
        import nat_guest
        import tomllib

        topology = tomllib.loads(nat_guest.topology("coloc01"))
        self.assertEqual({host["id"]: host["roles"] for host in topology["hosts"]},
                         {"bastion": ["bastion"], "compute": ["compute", "gateway"], "workstation": ["workstation"]})
        route, = topology["routes"]
        self.assertEqual(route["gateway"], route["compute"])
        self.assertNotIn("gateway_access", route)
        self.assertNotIn("gateway-bastion", {entry["id"] for entry in topology["ssh_access"]})
        self.assertEqual(set(nat_guest.private_links("coloc01")), {"compute", "workstation"})
        self.assertNotIn("socket,id=link_gateway,listen=127.0.0.1:19120", nat.nat_network("bastion", "coloc01"))
        args = harness.container_command("dutkit-vm-" + "a" * 32, "sha256:test", nat="coloc01")
        self.assertIn("--network=none", args)
        self.assertEqual(args[-2:], ["--inside-nat", "coloc01"])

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
            "Dockerfile", "harness.py", "guest.py", "image_source.py", "lab.toml",
            "lan.py", "lan_guest.py", "nat.py", "nat_guest.py"})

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
