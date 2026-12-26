"""Run with python -m unittest discover -s tests"""

import json
import tempfile
import unittest
from pathlib import Path

from workers.pi import keycode, manifest, resolve


class InterfaceTests(unittest.TestCase):
    def test_fixture(self):
        pi = manifest(Path(__file__).parent / "fixture")
        entry, patch = resolve(
            pi, "Desktop", "Test", {"name": "Click", "option": {"Location": {"X": "42"}}}
        )
        self.assertEqual(entry, "Inspect")
        self.assertEqual(patch["Inspect"]["action"]["param"]["target"], [42, 15, 1, 1])
        with self.assertRaises(ValueError):
            resolve(
                pi,
                "Desktop",
                "Test",
                {"name": "Click", "option": {"Location": {"X": "not an integer"}}},
            )
        self.assertEqual(keycode("E", "WlRoots"), 18)
        self.assertEqual(keycode("E", "Adb"), 33)
        self.assertEqual(keycode("F4", "Win32"), 115)

    def test_imports_and_options(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "interface.json").write_text("""{"interface_version":2, // comment
                "controller":[{"name":"C","type":"Adb"}],
                "resource":[{"name":"R"}], "import":["part.json"],}""")
            (root / "part.json").write_text(
                json.dumps(
                    {
                        "task": [{"name": "One", "entry": "Entry", "option": ["Enabled"]}],
                        "option": {
                            "Enabled": {
                                "type": "switch",
                                "cases": [{"name": "On", "option": ["Items"]}, {"name": "Off"}],
                            },
                            "Items": {
                                "type": "checkbox",
                                "cases": [
                                    {"name": "A", "pipeline_override": {"Entry": {"a": 1}}},
                                    {
                                        "name": "B",
                                        "pipeline_override": {"Entry": {"b": "http://host"}},
                                    },
                                ],
                            },
                        },
                    }
                )
            )
            pi = manifest(root)
            task = {"name": "One", "option": {"Items": ["A", "B"]}}
            self.assertEqual(
                resolve(pi, "C", "R", task)[1], {"Entry": {"a": 1, "b": "http://host"}}
            )
            task["option"]["Enabled"] = "Off"
            with self.assertRaises(ValueError):
                resolve(pi, "C", "R", task)
            (root / "interface.json").write_text('{"interface_version":2,"import":["../bad"]}')
            with self.assertRaises(ValueError):
                manifest(root)
