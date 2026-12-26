import sys
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from workers.display import window_controller
from workers.pi import resolve, window_keymap


def hotkey(ctrl, placeholders, binding="Ctrl+Alt+E"):
    project = {
        "controller": [{"name": "C", **ctrl}],
        "resource": [{"name": "R"}],
        "task": [{"name": "Run", "entry": "Node", "option": ["Shortcut"]}],
        "option": {
            "Shortcut": {
                "type": "hotkey",
                "hotkeys": [{"name": "K", "default": binding}],
                "pipeline_override": {"Node": {"key": placeholders}},
            }
        },
    }
    return resolve(project, "C", "R", {"name": "Run"})[1]["Node"]["key"]


class HotkeyTests(unittest.TestCase):
    def test_modifier_syntax_and_legacy_aliases(self):
        fields = ["{K}.modifier1", "{K}.modifier2", "{K}.primary", "{K}"]
        ctrl = {"type": "WlRoots"}
        self.assertEqual(hotkey(ctrl, fields), [29, 56, 18, 18])
        self.assertEqual(hotkey({"type": "Adb"}, fields), [113, 57, 33, 33])
        self.assertEqual(hotkey({"type": "Win32"}, fields), [17, 18, 69, 69])
        aliases = ["{K.modifier1}", "{K}.modifiers[1]", "{K.primary}", "{K.modifiers[0]}"]
        self.assertEqual(hotkey(ctrl, aliases), [29, 56, 18, 29])
        for missing in ("{K}.modifier2", "{K.modifier2}"):
            with self.assertRaisesRegex(ValueError, "missing hotkey"):
                hotkey(ctrl, missing, "Ctrl+E")

    def test_pipeline_and_generated_keys_translate_exactly_once(self):
        events = []
        display = SimpleNamespace(press=lambda *args: events.append(args) or True)
        with patch.dict(sys.modules, {"maa.controller": SimpleNamespace(CustomController=object)}):
            for kind in ("WlRoots", "Linux"):
                ctrl = {"type": kind, kind.lower(): {"use_win32_vk_code": True}}
                device = window_controller(display, window_keymap(ctrl))
                self.assertEqual(hotkey(ctrl, "{K.primary}", "R"), 82)
                for vk, evdev in [(164, 56), (27, 1), (82, 19), (115, 62), (123, 88)]:
                    self.assertTrue(device.click_key(vk))
                    self.assertEqual(events, [("key", evdev, True), ("key", evdev, False)])
                    events.clear()
                self.assertFalse(device.click_key(255))
                self.assertEqual(events, [])
                ctrl[kind.lower()]["use_win32_vk_code"] = False
                native = window_controller(display, window_keymap(ctrl))
                self.assertEqual(hotkey(ctrl, "{K.primary}", "R"), 19)
                self.assertTrue(native.click_key(27))
                self.assertEqual(events, [("key", 27, True), ("key", 27, False)])
                events.clear()

    def test_win32_controller_mapped_to_local_desktop(self):
        ctrl = {"type": "Win32"}
        vk = hotkey(ctrl, ["{K.primary}"], "E")[0]
        self.assertEqual(window_keymap(ctrl)[vk], 18)
