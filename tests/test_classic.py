"""Pure callback fixtures. No device, resources or MaaCore installation required."""

import io
import json
import unittest
from contextlib import redirect_stdout
from unittest.mock import Mock, patch

from workers.classic import _maa_event, classic


def logged(code, payload):
    buf = io.StringIO()
    if isinstance(payload, dict):
        payload = json.dumps(payload).encode()
    with redirect_stdout(buf):
        _maa_event(code, payload)
    return buf.getvalue().splitlines()


class ClassicEvents(unittest.TestCase):
    def test_standard_chains_only_and_original_events(self):
        for code, label in [(10001, "started"), (10002, "completed"), (10000, "failed"), (10004, "stopped")]:
            event = {"taskchain": "Recruit", "details": {"nickname": "PRIVATE", "uid": 987654321}}
            self.assertEqual(
                logged(code, event), [f"MaaCore event {code}", f"MaaCore Recruit {label}"]
            )
            event["taskchain"] = "my task\nPRIVATE"
            self.assertEqual(logged(code, event), [f"MaaCore event {code}"])
        self.assertEqual(logged(3, {"finished_tasks": ["PRIVATE"]}), ["MaaCore event 3"])

    def test_settlement_shows_only_recognized_counts(self):
        data = {"cur_times": 6, "annihilation_weekly_process": [1200, 1800], "drops": ["PRIVATE"]}
        event = {"taskchain": "Fight", "what": "StageDrops", "details": data}
        self.assertEqual(
            logged(20003, event),
            ["MaaCore Fight battles completed in this batch 6", "MaaCore Fight weekly Annihilation progress 1200/1800"],
        )
        data["annihilation_weekly_process"] = [1800, 1800]
        del data["cur_times"]
        self.assertEqual(logged(20003, event), ["MaaCore Fight weekly Annihilation progress 1800/1800 limit reached"])
        self.assertEqual(logged(20001, event), [])

    def test_medicine_quantity_and_stone_confirmation_are_distinct(self):
        event = {"taskchain": "Fight", "what": "UseMedicine", "details": {"count": 2}}
        self.assertEqual(logged(20003, event), ["MaaCore Fight Sanity potions used 2"])
        event = {
            "taskchain": "Fight",
            "subtask": "ProcessTask",
            "details": {"task": "StoneConfirm"},
        }
        self.assertEqual(logged(20001, event), [])
        self.assertEqual(logged(20002, event), ["MaaCore Fight completed the Originium confirmation step"])

    def test_only_matching_infrastructure_steps(self):
        event = {
            "taskchain": "Infrast",
            "subtask": "InfrastTradeTask",
            "details": {"facility": "Trade", "operators": ["PRIVATE"]},
        }
        self.assertEqual(logged(20002, event), ["MaaCore Infrast Trade completed the facility step"])
        event["details"]["facility"] = "PRIVATE"
        self.assertEqual(logged(20002, event), [])

    def test_malformed_or_sensitive_data_does_not_escape_callback(self):
        for raw in (
            None,
            b"[",
            b"\xff",
            b"[]",
            {"taskchain": []},
            {"taskchain": "Fight", "details": 4},
        ):
            self.assertEqual(logged(20003, raw), [])
        for bad in (False, 987654321, -1, "PRIVATE", {}, None):
            event = {"taskchain": "Fight", "what": "StageDrops"}
            event["details"] = {"cur_times": bad, "annihilation_weekly_process": [bad, bad]}
            self.assertEqual(logged(20003, event), [])
            event.update(what="UseMedicine", details={"count": bad})
            self.assertEqual(logged(20003, event), [])


class StartupGate(unittest.TestCase):
    def run_daily(self, fail):
        core = Mock()
        core.AsstRunning.return_value = False
        core.AsstGetVersion.return_value = b"fixture"
        calls = []

        def start(instance):
            callback = core.AsstCreateEx.call_args.args[0]
            calls.append("start")
            callback(10000 if fail else 10002, b"{}", None)
            callback(3, b"{}", None)
            return True

        core.AsstStart.side_effect = start
        core.AsstAppendTask.side_effect = lambda _, name, params: calls.append(name) or 1
        steps = ["StartUp", "Fight", "Award"]
        cfg = dict(maa=".", serial="fixture", maa_tasks=steps)
        job = dict(engine="maa", tasks=[{"type": name} for name in steps])
        with patch("workers.classic.C.CDLL", return_value=core), redirect_stdout(io.StringIO()):
            if fail:
                with self.assertRaisesRegex(RuntimeError, "No further steps were sent"):
                    classic(cfg, job)
            else:
                classic(cfg, job)
        core.AsstDestroy.assert_called_once()
        return calls

    def test_wakeup_error_even_with_completion_keeps_battles_out_of_queue(self):
        self.assertEqual(self.run_daily(True), [b"StartUp", "start"])

    def test_successful_wakeup_releases_remaining_batch_in_order(self):
        self.assertEqual(self.run_daily(False), [b"StartUp", "start", b"Fight", b"Award", "start"])
