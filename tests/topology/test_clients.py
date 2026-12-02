"""Optional actual-client bundle must not copy workstation homes/configuration."""
import unittest

import client_acceptance


class ClientSafety(unittest.TestCase):
    def test_only_explicit_client_harness_sources_are_bundled(self):
        self.assertEqual(client_acceptance.SOURCES, {"client_run.py": "tests/clients/run.py", "local_llm.py": "tests/clients/local_llm.py"})

    def test_native_client_artifacts_are_explicit_redacted_logs(self):
        self.assertEqual(set(client_acceptance.ARTIFACTS), {"invocation.stdout", "fixture.json", "catalog.json"})


if __name__ == "__main__":
    unittest.main()
