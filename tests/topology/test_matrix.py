"""Topology placements and namespace policy, without touching Docker."""
import unittest

import matrix
import run
from unittest.mock import patch


class MatrixSafety(unittest.TestCase):
    def test_composite_diagnostics_are_read_only_and_do_not_claim_host_or_hardware_health(self):
        values = {
            "connect": {"ok": True, "data": {"mcp_compatible": True, "tool_count": 11,
                "profile_written": False, "hardware_verified": False, "health": {"backend": "mock"}}},
            "status": {"ok": True, "data": {"backend": "mock", "hardware_verified": False,
                "atomic_snapshot": False, "transport_service_verified": False, "devices": [
                    {"device_id": "bench-uart-01", "leased": False},
                    {"device_id": "bench-probe-01", "leased": False},
                    {"device_id": "bench-usb-01", "leased": False}]}},
        }
        invoked = []
        def cli(name):
            invoked.append(name)
            return values[name]
        run.accept_diagnostics(cli)
        self.assertEqual(invoked, ["connect", "status"])
        values["connect"]["data"]["profile_written"] = True
        with self.assertRaises(RuntimeError):
            run.accept_diagnostics(cli)

    def test_exact_named_role_placements(self):
        self.assertEqual(matrix.PLACEMENTS["NAT-01"], {"gateway": "gateway", "workstation": "gateway", "compute": "compute", "bastion": "bastion"})
        self.assertEqual(matrix.PLACEMENTS["NAT-02"]["workstation"], "compute")
        self.assertEqual(len(set(matrix.PLACEMENTS["NAT-03"].values())), 4)
        self.assertEqual(matrix.PLACEMENTS["COLOC-01"]["gateway"], "compute")
        self.assertEqual(len(set(matrix.PLACEMENTS["COLOC-02"].values())), 1)
        self.assertEqual(matrix.PLACEMENTS["COLOC-03"]["gateway"], "bastion")

    def test_nat_is_routed_masquerade_not_shared_bridge(self):
        rules = matrix.router_rules("eth0", "eth1", "10.201.1.0/24", "10.201.0.10")
        self.assertIn("masquerade", rules)
        self.assertIn("ct state established,related accept", rules)
        self.assertIn("policy drop", rules)
        self.assertIn("dutkit-deny-ingress", rules)
        self.assertIn("tcp dport 22", rules)

    def test_bastion_profiles_separate_directions_and_listeners(self):
        config = matrix.bastion_config(28765)
        for expected in ("MaxSessions 0", "GatewayPorts no", "Match User gatewaylink",
                         "AllowTcpForwarding remote", "PermitListen 127.0.0.1:28765",
                         "Match User computelink", "PermitListen 127.0.0.1:2222",
                         "PermitOpen 127.0.0.1:28765", "Match User jump",
                         "PermitOpen 127.0.0.1:2222"):
            self.assertIn(expected, config)

    def test_only_owned_router_or_private_host_can_add_net_admin(self):
        self.assertTrue(matrix.net_admin_allowed("router-gateway", True))
        self.assertTrue(matrix.net_admin_allowed("gateway", True))
        self.assertFalse(matrix.net_admin_allowed("bastion", True))
        self.assertFalse(matrix.net_admin_allowed("compute", False))

    def test_scenario_groups_have_no_silent_skips(self):
        self.assertEqual(len(matrix.scenarios("all")), 7)
        self.assertEqual(matrix.scenarios("nat"), ["NAT-01", "NAT-02", "NAT-03"])
        with self.assertRaises(ValueError):
            matrix.scenarios("unknown")

    def test_nft_input_reaches_container_stdin(self):
        lab = run.Lab("image")
        lab.containers["router"] = lab.prefix + "-router-compute"
        with patch.object(run, "command") as command:
            lab.exec("router", ["nft", "-f", "-"], data=b"rules")
        self.assertIn("--interactive", command.call_args.args[0])

    def test_namespace_capabilities_are_scoped_in_actual_create_arguments(self):
        lab = matrix.MatrixLab("image", "NAT-03")
        for host, needs_cap in (("bastion", False), ("compute", True), ("router-compute", True)):
            with patch.object(run, "command") as command, patch.object(lab, "exec"), patch("builtins.print"):
                lab.container_create(host, "private-network")
            args = command.call_args_list[0].args[0]
            self.assertEqual("--cap-add=NET_ADMIN" in args, needs_cap)
            for forbidden in ("--privileged", "--publish", "--volume", "--device", "--network=host"):
                self.assertNotIn(forbidden, args)

    def test_resource_names_reject_foreign_and_unscoped_routers(self):
        for value in ("router-compute", "dutkit-topology-" + "a" * 32 + "-router-foreign"):
            with self.assertRaises(ValueError):
                run.owned_name(value)


if __name__ == "__main__":
    unittest.main()
