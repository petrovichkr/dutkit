"""Artifact and payload boundaries for the cached-image runtime fallback."""

import json
from pathlib import Path
import tarfile
import tempfile
import unittest

import runtime


class RuntimeTests(unittest.TestCase):
    def test_artifacts_are_selected_from_owned_target_only(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "build"
            target.mkdir()
            executable = target / "test-executable"
            executable.write_bytes(b"executable")
            entry = {"reason": "compiler-artifact", "executable": str(executable),
                     "profile": {"test": True}, "target": {"name": "fixture"}}
            selected = runtime.artifacts(json.dumps(entry), target, True)
            self.assertEqual(selected[str(executable)]["sha256"], runtime.sha(executable))
            entry["executable"] = "/bin/sh"
            with self.assertRaises(ValueError):
                runtime.artifacts(json.dumps(entry), target, True)

    def test_payload_preserves_paths_but_only_copies_selected_files(self):
        with tempfile.TemporaryDirectory() as directory:
            owned = Path(directory)
            source = owned / "snapshot"
            source.mkdir()
            (source / "Cargo.toml").write_text("source\n")
            (source / "unselected.db").write_text("private\n")
            exe = owned / "executable"
            exe.write_bytes(b"ELF")
            runner = owned / "run.sh"
            runner.write_text("exit 0\n")
            archive = owned / "runtime.tar"
            runtime.runtime_tar(archive, source, ["Cargo.toml"], {str(exe): {}}, runner)
            with tarfile.open(archive) as payload:
                files = [member for member in payload.getmembers() if member.isfile()]
                self.assertEqual({member.name for member in files},
                                 {str(path).lstrip("/") for path in [source / "Cargo.toml", exe, runner]})
                self.assertTrue(all((member.uid, member.gid) == (10001, 10001) for member in files))
                self.assertEqual(payload.getmember(str(exe).lstrip("/")).mode, 0o755)


if __name__ == "__main__":
    unittest.main()
