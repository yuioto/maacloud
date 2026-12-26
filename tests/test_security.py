import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from workers.framework import program_path


class LocalPolicy(unittest.TestCase):
    def test_subprocesses_require_local_trust(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            with self.assertRaises(PermissionError):
                program_path(root, "agent/cpp-algo", {})
            approved = {"trust_agents": True}
            with self.assertRaises(ValueError):
                program_path(root, "../other", approved)
            self.assertEqual(
                program_path(root, "agent/cpp-algo", approved), root / "agent/cpp-algo"
            )
            approved["interpreters"] = {"python": sys.executable}
            self.assertEqual(program_path(root, "python", approved), Path(sys.executable))
