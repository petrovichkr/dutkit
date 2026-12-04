"""Runner regression tests; these do not claim product/client interoperability."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request

from local_llm import LocalLLM, health_tool, successful_envelope
from run import configure, isolated_env, native_tool_envelope, ready, redact, stop, write_private


class ClientsTest(unittest.TestCase):
    def test_timed_source_evidence_is_bounded_binary_and_lease_private(self):
        import base64
        from run import uart_evidence
        fixed = {"untrusted": True, "lease_id": "lease-1-1", "data_base64": base64.b64encode(bytes([0,255,194,163,10])).decode()}
        self.assertEqual(uart_evidence(fixed, "lease-1-1", False), 5)
        ticks = {**fixed, "data_base64": base64.b64encode(bytes([0,255,84,10])*3).decode()}
        self.assertEqual(uart_evidence(ticks, "lease-1-1", True), 12)
        for bad in [{**ticks, "lease_id": "lease-2-1"}, {**ticks, "untrusted": False},
                    {**ticks, "data_base64": ""}, {**ticks, "data_base64": "AA=="},
                    {**ticks, "data_base64": base64.b64encode(bytes([0,255,84,10])*1025).decode()}, fixed]:
            with self.assertRaises((ValueError, RuntimeError)):
                uart_evidence(bad, "lease-1-1", True)

    def test_native_cli_profile_proposals_are_used_without_raw_bearers_or_global_changes(self):
        import tomllib
        endpoint = "http://127.0.0.1:12345/mcp"
        proposals = {
            "opencode": {"format": "json", "configuration": {"$schema": "https://opencode.ai/config.json",
                "mcp": {"servers": {"dutkit": {"type": "remote", "url": endpoint,
                    "oauth": False, "protocol": "legacy", "codemode": False,
                    "headers": {"Authorization": "Bearer {env:DUTKIT_MCP_BEARER}"}}}}}},
            "codex": {"format": "toml", "contents": f'[mcp_servers.dutkit]\nurl = "{endpoint}"\nbearer_token_env_var = "DUTKIT_MCP_BEARER"\n'},
        }
        for client, proposal in proposals.items():
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                isolated_env(root)
                configure(client, root, endpoint, "http://127.0.0.1:12346/v1", profile=proposal)
                if client == "opencode":
                    actual = json.loads((root / "config/opencode/opencode.json").read_text())
                    self.assertEqual(actual["mcp"], proposal["configuration"]["mcp"])
                else:
                    actual = tomllib.loads((root / "codex/config.toml").read_text())
                    self.assertEqual(actual["mcp_servers"]["dutkit"]["bearer_token_env_var"], "DUTKIT_MCP_BEARER")
                bad = dict(proposal)
                if client == "codex":
                    bad["contents"] = proposal["contents"].replace(endpoint, "https://evil.invalid/mcp")
                else:
                    bad["configuration"] = {**proposal["configuration"], "permissions": [{"effect": "allow"}]}
                with self.assertRaises(ValueError):
                    configure(client, root, endpoint, "http://127.0.0.1:12346/v1", profile=bad)

    def test_environment_is_allowlisted_and_private(self):
        with tempfile.TemporaryDirectory() as directory:
            env = isolated_env(Path(directory))
            self.assertNotIn("OPENAI_API_KEY", env)
            self.assertNotIn("OPENCODE_SERVER", env)
            self.assertNotIn("SSH_AUTH_SOCK", env)
            for key in ("HOME", "CODEX_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME",
                        "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
                path = Path(env[key])
                self.assertTrue(path.is_relative_to(directory))
                self.assertEqual(path.stat().st_mode & 0o777, 0o700)

    def test_private_write_does_not_overwrite_foreign_file(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "config"
            write_private(path, "owned")
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                write_private(path, "replacement")
            self.assertEqual(path.read_text(), "owned")

    def test_secret_redaction_includes_synthetic_keys(self):
        token = "ab" * 32
        output = redact(f'{token} Bearer {token} fixture-not-a-secret', token)
        self.assertNotIn(token, output)
        self.assertNotIn("fixture-not-a-secret", output)
        self.assertNotIn("Bearer ab", output)
        safe = "Bearer {env:DUTKIT_MCP_BEARER}"
        self.assertEqual(redact(safe, token), safe)
        self.assertNotIn("DUTKIT_MCP_BEARER", redact(safe + "suffix", token))

    def test_legacy_config_and_local_inference(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            isolated_env(root)
            configure("opencode", root, "http://127.0.0.1:12345/mcp", "http://127.0.0.1:12346/v1")
            config = json.loads((root / "config/opencode/opencode.json").read_text())
            mcp = config["mcp"]["servers"]["dutkit"]
            self.assertEqual(mcp["protocol"], "legacy")
            self.assertFalse(mcp["oauth"])
            self.assertFalse(mcp["codemode"])
            self.assertIn("{env:DUTKIT_ACCEPTANCE_TOKEN}", mcp["headers"]["Authorization"])

    def test_codex_approves_only_health_in_private_config(self):
        import tomllib

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            isolated_env(root)
            configure("codex", root, "http://127.0.0.1:12345/mcp", "http://127.0.0.1:12346/v1")
            config = tomllib.loads((root / "codex/config.toml").read_text())
            server = config["mcp_servers"]["dutkit"]
            self.assertEqual(server["enabled_tools"], ["lab_health"])
            self.assertEqual(server["tools"]["lab_health"]["approval_mode"], "approve")
            self.assertEqual(config["approval_policy"], "never")
            self.assertFalse(config["model_providers"]["fixture"]["requires_openai_auth"])

    def test_opencode_acquire_permission_is_narrow(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            isolated_env(root)
            configure("opencode", root, "http://127.0.0.1:12345/mcp", "http://127.0.0.1:12346/v1",
                      tool="lab_acquire")
            config = json.loads((root / "config/opencode/opencode.json").read_text())
            self.assertEqual(config["permissions"][1]["action"], "dutkit_lab_acquire")

    def test_codex_explicit_uart_tool_permission_is_narrow(self):
        import tomllib

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            isolated_env(root)
            configure("codex", root, "http://127.0.0.1:12345/mcp", "http://127.0.0.1:12346/v1",
                      tool="uart_read_logs")
            server = tomllib.loads((root / "codex/config.toml").read_text())["mcp_servers"]["dutkit"]
            self.assertEqual(server["enabled_tools"], ["uart_read_logs"])
            self.assertEqual(list(server["tools"]), ["uart_read_logs"])
            self.assertEqual(server["tools"]["uart_read_logs"]["approval_mode"], "approve")

    def test_responses_fixture_preserves_exact_tool_arguments(self):
        arguments = {"device_id": "bench-uart-01", "lease_id": "lease-1-1"}
        with LocalLLM(tool="uart_read_logs", arguments=arguments) as fixture:
            item = fixture.response_events("mcp__dutkit.uart_read_logs")[1]["item"]
            self.assertEqual(json.loads(item["arguments"]), arguments)
            self.assertEqual(item["namespace"], "mcp__dutkit")

    def test_ready_accepts_only_ephemeral_loopback(self):
        for address, valid in (("127.0.0.1:12345", True), ("0.0.0.0:12345", False),
                               ("127.0.0.1:0", False), ("127.0.0.1:99999", False)):
            code = "import sys,json; print(json.dumps({'event':'ready','address':sys.argv[1]}),file=sys.stderr,flush=True); sys.stdin.readline()"
            process = subprocess.Popen([sys.executable, "-c", code, address],
                stdin=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
            try:
                if valid:
                    self.assertEqual(ready(process, time.monotonic() + 2), "http://127.0.0.1:12345/mcp")
                else:
                    with self.assertRaises(RuntimeError):
                        ready(process, time.monotonic() + 2)
            finally:
                stop(process)
                process.stdin.close()
                process.stderr.close()

    def test_health_tool_requires_actual_catalog(self):
        self.assertEqual(health_tool([{"function": {"name": "dutkit_lab_health"}}]), "dutkit_lab_health")
        self.assertEqual(health_tool([{"name": "mcp__dutkit__lab_health"}]), "mcp__dutkit__lab_health")
        namespaced = [{"type": "namespace", "name": "mcp__dutkit",
                       "tools": [{"type": "function", "name": "lab_health"}]}]
        self.assertEqual(health_tool(namespaced), "mcp__dutkit.lab_health")
        item = LocalLLM.response_events(None, "mcp__dutkit.lab_health")[1]["item"]
        self.assertEqual(item["namespace"], "mcp__dutkit")
        self.assertEqual(item["name"], "lab_health")
        with self.assertRaises(ValueError):
            health_tool([{"name": "shell"}])

    def test_envelope_not_model_assertion_or_domain_error(self):
        self.assertFalse(successful_envelope("success"))
        self.assertFalse(successful_envelope({"ok": True}))
        self.assertFalse(successful_envelope({"ok": False, "request_id": "r", "error": {}}))
        self.assertTrue(successful_envelope({"content": [{"text": json.dumps({
            "ok": True, "request_id": "r", "data": {"version": "test"}})}]}))
        envelope = json.dumps({"ok": True, "request_id": "r", "data": {}})
        self.assertTrue(successful_envelope("Wall time: 0.0423 seconds\nOutput:\n" + envelope))
        self.assertFalse(successful_envelope("The assistant says: " + envelope))

    def test_native_completed_tool_event_not_assistant_text(self):
        envelope = {"ok": True, "request_id": "r", "data": {}}
        event = {"type": "tool_use", "part": {"tool": "dutkit_lab_health", "state": {
            "status": "completed", "output": json.dumps(envelope)}}}
        self.assertEqual(native_tool_envelope(json.dumps(event), "opencode", "lab_health"), envelope)
        event["type"] = "text"
        self.assertIsNone(native_tool_envelope(json.dumps(event), "opencode", "lab_health"))

    def test_native_busy_requires_tool_error_event_and_matching_code(self):
        envelope = {"ok": False, "request_id": "r", "error": {"code": "BUSY"}}
        event = {"type": "tool_use", "part": {"tool": "dutkit_lab_stand_acquire",
                 "state": {"status": "error", "error": json.dumps(envelope)}}}
        self.assertEqual(native_tool_envelope(json.dumps(event), "opencode",
                                              "lab_stand_acquire", "BUSY"), envelope)
        self.assertIsNone(native_tool_envelope(json.dumps(event), "opencode",
                                               "lab_stand_acquire", "FORBIDDEN"))
        event["type"] = "text"
        self.assertIsNone(native_tool_envelope(json.dumps(event), "opencode",
                                               "lab_stand_acquire", "BUSY"))

    def test_native_codex_tool_must_be_completed_and_matching_server(self):
        envelope = {"ok": True, "request_id": "r", "data": {}}
        event = {"type": "item.completed", "item": {"type": "mcp_tool_call", "server": "dutkit",
            "tool": "lab_health", "status": "completed", "error": None,
            "result": {"structured_content": envelope}}}
        self.assertEqual(native_tool_envelope(json.dumps(event), "codex", "lab_health"), envelope)
        event["item"]["status"] = "failed"
        self.assertIsNone(native_tool_envelope(json.dumps(event), "codex", "lab_health"))

    def test_local_fixture_emits_tool_call_and_observes_result(self):
        # This is the inference protocol only, never hand-written MCP JSON-RPC.
        with LocalLLM() as fixture:
            body = {"tools": [{"type": "function", "name": "mcp__dutkit__lab_health"}], "input": []}
            request = urllib.request.Request(fixture.url + "/responses", data=json.dumps(body).encode(),
                                             headers={"Content-Type": "application/json"})
            with urllib.request.urlopen(request, timeout=2) as response:
                stream = response.read().decode()
            self.assertIn('"name": "mcp__dutkit__lab_health"', stream)
            body["input"] = [{"type": "function_call_output", "call_id": "call_health",
                "output": json.dumps({"ok": True, "request_id": "r", "data": {}})}]
            request.data = json.dumps(body).encode()
            with urllib.request.urlopen(request, timeout=2) as response:
                self.assertIn("fixture complete", response.read().decode())
            self.assertTrue(successful_envelope(fixture.results))
            self.assertFalse(fixture.errors)

    def test_fixture_refuses_arbitrary_inference_routes(self):
        with LocalLLM() as fixture:
            request = urllib.request.Request(fixture.url + "/not-an-api", data=b"{}")
            try:
                urllib.request.urlopen(request, timeout=2)
            except urllib.error.HTTPError as error:
                self.assertEqual(error.code, 400)
                error.close()
            else:
                self.fail("unexpected inference route was accepted")
            self.assertTrue(fixture.errors)


if __name__ == "__main__":
    unittest.main()
