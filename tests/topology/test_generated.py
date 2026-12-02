"""Offline safety and independent-oracle tests for generated-plan acceptance."""
import json
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch
from types import SimpleNamespace

import generated


class GeneratedSafety(unittest.TestCase):
    def test_fixtures_are_strict_toml_with_distinct_nat_accounts(self):
        fixtures = generated.fixtures()
        self.assertEqual(set(fixtures), {"lan", "nat", "colocated"})
        for case in fixtures.values():
            parsed = tomllib.loads(case["toml"])
            self.assertEqual(parsed["schema_version"], 1)
            self.assertEqual(set(case["hosts"]), {h["id"] for h in parsed["hosts"]})
        nat = tomllib.loads(fixtures["nat"]["toml"])
        users = [a["user"] for a in nat["ssh_access"]]
        self.assertEqual(len(users), len(set(users)))

    def test_expected_policies_use_changed_not_example_ports(self):
        cases = generated.fixtures()
        self.assertEqual(cases["lan"]["hosts"]["gateway"]["machine"],
                         {"direction": "local", "open": ["127.0.0.1:9411"], "listen": []})
        policies = cases["nat"]["hosts"]["bastion"]
        self.assertEqual(policies["compute_forward"]["direction"], "yes")
        self.assertEqual(policies["compute_forward"]["open"], ["127.0.0.1:29413"])
        self.assertEqual(policies["compute_forward"]["listen"], ["127.0.0.1:2413"])
        self.assertEqual(policies["gateway_forward"]["direction"], "remote")
        self.assertTrue(all(not p for p in cases["colocated"]["hosts"].values()))

    def test_only_bounded_sshd_basename_is_selected(self):
        valid = {"path": "sshd/dutkit-lab-machine.conf", "contents": "Match all\n"}
        self.assertEqual(generated.sshd_files({"files": [valid]}), [valid])
        self.assertEqual(generated.sshd_files({"files": [
            {"path": "systemd/dutkit-lab-machine.service", "contents": "unit"}]}), [])
        for path in ("sshd/../../etc/ssh.conf", "sshd/x/y.conf", "sshd/.conf"):
            with self.assertRaises(ValueError):
                generated.sshd_files({"files": [{"path": path, "contents": "x"}]})
        with self.assertRaises(ValueError):
            generated.sshd_files({"files": [valid, valid]})
        with self.assertRaises(ValueError):
            generated.sshd_files({"files": [{**valid, "contents": "x" * 65537}]})

    def test_domain_envelope_required(self):
        self.assertEqual(generated.plan_data(b'{"ok":true,"data":{"files":[]}}'), {"files": []})
        for value in ({"ok": False}, {"data": {}}, {"ok": True, "data": []}):
            with self.assertRaises(ValueError):
                generated.plan_data(json.dumps(value).encode())

    def test_immutable_owned_image_and_exact_base_required(self):
        image = "sha256:" + "a" * 64
        base = "debian:13-slim@sha256:" + "b" * 64
        inspected = {"Id": image, "Config": {"Labels": {"org.dutkit.test": "topology"}},
                     "RootFS": {"Layers": ["base", "tools"]}}
        origin = {"RootFS": {"Layers": ["base"]}}
        replies = [SimpleNamespace(stdout=json.dumps([v]).encode()) for v in (inspected, origin)]
        with patch.object(generated.run, "command", side_effect=replies):
            self.assertEqual(generated.verify_image(image, base), image)
        for bad in ("latest", "dutkit:tag", image + "\n"):
            with self.assertRaises(ValueError), patch.object(generated.run, "command") as invoked:
                generated.verify_image(bad, base)
            invoked.assert_not_called()
        for change in ({"Config": {"Labels": {}}}, {"RootFS": {"Layers": ["foreign"]}},
                       {"Id": "sha256:" + "c" * 64}):
            replies = [SimpleNamespace(stdout=json.dumps([{**inspected, **change}]).encode()),
                       SimpleNamespace(stdout=json.dumps([origin]).encode())]
            with patch.object(generated.run, "command", side_effect=replies), self.assertRaises(ValueError):
                generated.verify_image(image, base)

    def test_container_is_single_owned_network_none_without_capabilities(self):
        lab = generated.ParserLab("sha256:" + "a" * 64)
        with patch.object(generated.run, "command") as invoked:
            lab.start()
        create = invoked.call_args_list[0].args[0]
        self.assertEqual(create[create.index("--network") + 1], "none")
        self.assertIn("org.dutkit.test=topology", create)
        self.assertIn("--cap-drop=ALL", create)
        for forbidden in ("--privileged", "-v", "--volume", "--publish", "--device", "NET_ADMIN"):
            self.assertNotIn(forbidden, create)
        self.assertEqual(len(lab.containers), 1)
        self.assertIsNone(lab.network)

    def test_sshd_effective_projection_is_not_substring_matching(self):
        raw = b"maxsessions 0\npermitopen 127.0.0.1:9411\npermitlisten none\n"
        self.assertEqual(generated.projection(raw)["permitopen"], ["127.0.0.1:9411"])
        with self.assertRaises(ValueError):
            generated.projection(raw + b"maxsessions 10\n")

    def test_wrong_port_or_extra_permission_fails_independent_oracle(self):
        expected = generated.fixtures()["lan"]["hosts"]["gateway"]["machine"]
        effective = {key: value.split() for key, value in generated.MACHINE_POLICY.items()}
        effective.update(allowtcpforwarding=["local"], permitopen=["127.0.0.1:9411"], permitlisten=["none"])
        generated.assert_machine(effective, expected)
        for change in ({"permitopen": ["127.0.0.1:9412"]}, {"permitlisten": ["any"]},
                       {"maxsessions": ["10"]}, {"allowtcpforwarding": ["yes"]},
                       {"permitopen": ["127.0.0.1:9411", "127.0.0.1:22"]}):
            with self.assertRaises(RuntimeError):
                generated.assert_machine({**effective, **change}, expected)

    def test_match_reset_or_engineer_restriction_leak_is_detected(self):
        effective = {key: value.split() for key, value in generated.ENGINEER_POLICY.items()}
        generated.assert_engineer(effective)
        with self.assertRaises(RuntimeError):
            generated.assert_engineer({**effective, "maxsessions": ["0"]})

    def test_private_artifacts(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "fixture.toml"
            generated.run.private(path, generated.fixtures()["lan"]["toml"])
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    def test_parser_invokes_syntax_and_user_specific_effective_policy(self):
        effective = "".join(key + " " + value + "\n" for key, value in generated.ENGINEER_POLICY.items()).encode()
        lab = SimpleNamespace(exec=unittest.mock.Mock(return_value=SimpleNamespace(stdout=effective)))
        with tempfile.TemporaryDirectory() as temporary:
            result = generated.accept_host(lab, Path(temporary), "lan-compute", {"files": []}, {})
        self.assertEqual(result["status"], "pass")
        calls = [call.args[1] for call in lab.exec.call_args_list]
        self.assertIn(["/usr/sbin/sshd", "-f", "/fixture/lan-compute/sshd_config", "-t"], calls)
        self.assertIn(["/usr/sbin/sshd", "-f", "/fixture/lan-compute/sshd_config", "-T", "-C",
                       "user=engineer,host=fixture.example.test,addr=127.0.0.1"], calls)
        # Include material is streamed explicitly, never a topology-defined path
        # passed to docker cp or a host-mounted directory.
        payload = json.loads(lab.exec.call_args_list[0].kwargs["data"])
        self.assertEqual(set(payload), {"sshd_config"})

    def test_colocated_plan_rejects_redundant_unit(self):
        with tempfile.TemporaryDirectory() as temporary, self.assertRaises(RuntimeError):
            generated.accept_host(None, Path(temporary), "colocated-all", {"files": [
                {"path": "systemd/dutkit-redundant.service", "contents": "unit"}]}, {})

    def test_empty_unit_set_is_explicitly_verified_not_unconditionally_not_run(self):
        effective = "".join(key + " " + value + "\n" for key, value in generated.ENGINEER_POLICY.items()).encode()
        lab = SimpleNamespace(exec=unittest.mock.Mock(return_value=SimpleNamespace(stdout=effective)))
        with tempfile.TemporaryDirectory() as temporary:
            result = generated.accept_host(lab, Path(temporary), "lan-compute", {"files": []}, {})
        self.assertEqual(result["systemd"], {"status": "not-applicable", "count": 0, "units": {}})

    def test_unit_paths_are_bounded_and_selected_without_execution(self):
        valid = {"path": "systemd/dutkit-lab-machine.service", "contents": "[Service]\nExecStart=/usr/bin/ssh\n"}
        self.assertEqual(generated.systemd_files({"files": [valid]}), [valid])
        for path in ("systemd/../foreign.service", "systemd/x/y.service", "systemd/x.timer"):
            with self.assertRaises(ValueError):
                generated.systemd_files({"files": [{**valid, "path": path}]})
        with self.assertRaises(ValueError):
            generated.systemd_files({"files": [valid, valid]})
        with self.assertRaises(ValueError):
            generated.systemd_files({"files": [{**valid, "contents": "x" * 65537}]})

    def test_static_verifier_has_no_generators_manager_or_dependency_suppression(self):
        lab = SimpleNamespace(exec=unittest.mock.Mock(return_value=SimpleNamespace(returncode=0, stdout=b"", stderr=b"")))
        unit = {"path": "systemd/dutkit-lab-machine.service", "contents": "fixture"}
        result = generated.verify_units(lab, "/fixture/test", [unit])
        self.assertEqual(result["status"], "pass")
        self.assertEqual(result["count"], 1)
        args = lab.exec.call_args.args[1]
        self.assertEqual(args, ["systemd-analyze", "--generators=no", "--man=no", "--no-pager",
                                "verify", "/fixture/test/systemd/dutkit-lab-machine.service"])
        self.assertEqual(lab.exec.call_args.kwargs, {"expected": None, "timeout": 30})

    def test_failed_static_verification_retains_bounded_redacted_exit_diagnostics(self):
        diagnostics = b"/fixture/test/systemd/dutkit-lab-machine.service: Bearer private-token " + b"x" * 5000
        lab = SimpleNamespace(exec=unittest.mock.Mock(return_value=SimpleNamespace(returncode=1, stdout=b"", stderr=diagnostics)))
        result = generated.verify_units(lab, "/fixture/test", [
            {"path": "systemd/dutkit-lab-machine.service", "contents": "fixture"}])
        self.assertEqual(result["status"], "fail")
        detail = result["units"]["systemd/dutkit-lab-machine.service"]
        self.assertEqual(detail["exit"], 1)
        self.assertLessEqual(len(detail["diagnostic"]), 4096)
        self.assertNotIn("private-token", detail["diagnostic"])
        self.assertNotIn("/fixture/test", detail["diagnostic"])

    def test_rejected_generated_unit_cannot_be_a_passing_host_case(self):
        effective = "".join(key + " " + value + "\n" for key, value in generated.ENGINEER_POLICY.items()).encode()
        lab = SimpleNamespace(exec=unittest.mock.Mock(return_value=SimpleNamespace(stdout=effective)))
        rejected = {"status": "fail", "count": 1, "units": {"fixture": {"exit": 1}}}
        plan = {"files": [{"path": "systemd/dutkit-lab-machine.service", "contents": "[Service]\n"}]}
        with tempfile.TemporaryDirectory() as temporary, patch.object(generated, "verify_units", return_value=rejected):
            result = generated.accept_host(lab, Path(temporary), "lan-compute", plan, {})
        self.assertEqual(result["status"], "fail")
        self.assertEqual(result["systemd"], rejected)

    def test_negative_control_requires_specific_execstart_rejection(self):
        lab = SimpleNamespace(exec=unittest.mock.Mock())
        for status, diagnostic in (("pass", ""), ("fail", "unrelated setup failure")):
            result = {"status": status, "units": {"systemd/dutkit-negative-control.service": {
                "exit": 1, "diagnostic": diagnostic}}}
            with patch.object(generated, "verify_units", return_value=result), self.assertRaises(RuntimeError):
                generated.invalid_unit_control(lab)


if __name__ == "__main__":
    unittest.main()
