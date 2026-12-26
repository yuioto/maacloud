"""Pure callback fixtures. No device, resources or MaaCore installation required."""

import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

from workers.classic import _maa_event, _pc_fight_rules, _pc_infrast_templates, _pc_rules, classic

try:
    from PIL import Image
except ImportError:
    Image = None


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

    def test_pre_battle_sanity_can_exceed_the_normal_limit(self):
        data = {"current_sanity": 210, "max_sanity": 206, "report_time": "PRIVATE"}
        event = {"taskchain": "Fight", "what": "SanityBeforeStage", "details": data}
        self.assertEqual(logged(20003, event), ["MaaCore Fight Sanity before battle 210/206"])
        for value in (True, -1, 123456, None, "PRIVATE"):
            data["current_sanity"] = value
            self.assertEqual(logged(20003, event), [])

    def test_selected_steps_report_observations_without_claiming_rewards(self):
        for chain, task, label in (
            ("Fight", "CloudChecked", "detected the Auto-Deploy check mark"),
            ("Mall", "StartToVisit", "clicked Visit Friends"),
            ("Mall", "CollectCredit", "clicked Collect Credit"),
            ("Award", "WeeklyTask", "clicked Weekly Missions"),
            ("Award", "ReceiveAward", "clicked Collect All"),
        ):
            data = dict(task=task, name="PRIVATE")
            event = dict(taskchain=chain, subtask="ProcessTask", details=data)
            self.assertEqual(logged(20001, event), [])
            self.assertEqual(logged(20002, event), [f"MaaCore {chain} {label}"])
            event["taskchain"] = "Custom"
            self.assertEqual(logged(20002, event), [])
            event["taskchain"] = chain
            for unknown in ("PRIVATE", [], None):
                data["task"] = unknown
                self.assertEqual(logged(20002, event), [])

    def test_only_matching_infrastructure_steps(self):
        event = {
            "taskchain": "Infrast",
            "subtask": "InfrastTradeTask",
            "details": {"facility": "Trade", "operators": ["PRIVATE"]},
        }
        self.assertEqual(logged(20002, event), ["MaaCore Infrast Trade completed the facility step"])
        event["details"]["facility"] = "PRIVATE"
        self.assertEqual(logged(20002, event), [])

    def test_shift_progress_redacts_staff_and_distinguishes_entry_from_confirmation(self):
        event = dict(
            taskchain="Infrast",
            subtask="InfrastPowerTask",
            what="EnterFacility",
            details={"facility": "Power", "index": 2, "operators": ["PRIVATE"]},
        )
        self.assertEqual(logged(20003, event), ["MaaCore Infrast Power 3 entered the facility"])
        event["what"] = "InfrastConfirmButton"
        self.assertEqual(logged(20003, event), ["MaaCore Infrast Power 3 completed the shift confirmation step"])
        for index in (True, -1, 10000000, "PRIVATE"):
            event["details"]["index"] = index
            self.assertEqual(logged(20003, event), [])

    def test_a_skipped_production_room_overrides_chain_completion(self):
        pending = set()
        events = io.StringIO()

        def room(step, name):
            payload = dict(
                taskchain="Infrast",
                subtask=f"Infrast{name}Task",
                what=step,
                details={"facility": name, "index": 0},
            )
            return _maa_event(20003, json.dumps(payload), pending)

        done = b'{"taskchain":"Infrast"}'
        with redirect_stdout(events):
            room("EnterFacility", "Trade")
            room("EnterFacility", "Mfg")
            room("InfrastConfirmButton", "Mfg")
            self.assertIn("missing shift confirmation", _maa_event(10002, done, pending))
            _maa_event(10001, done, pending)
            room("EnterFacility", "Mfg")
            room("InfrastConfirmButton", "Mfg")
            self.assertIsNone(_maa_event(10002, done, pending))
        self.assertIn("Trade 1 received no shift confirmation", events.getvalue())
        self.assertNotIn("Mfg 1 received no shift confirmation", events.getvalue())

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


class PcRules(unittest.TestCase):
    def test_desktop_reward_tabs_use_separate_labels_and_stop_repeated_dismissals(self):
        job = {"engine": "maa", "tasks": [{"type": "Award"}]}
        rules = _pc_rules({"maa_backend": "rrwl"}, job, "v6.17.5")
        daily, weekly = rules["DailyTask"], rules["WeeklyTask"]
        self.assertEqual(daily["text"], ["日常任务"])
        self.assertEqual(weekly["text"], ["周常任务"])
        self.assertEqual(daily["rectMove"], [0, 0, 0, 0])
        self.assertEqual(weekly["next"], ["ReceiveAward", "Stop"])
        self.assertEqual(rules["CloseTaskAwardDouble"]["next"], ["AwardFinished", "WeeklyTask"])
        self.assertFalse(_pc_rules({"maa_backend": "adb"}, job, "v6.17.5"))

    def test_stop_before_confirmation_only_for_automatic_desktop_shifts(self):
        cfg = {"maa_backend": "rrwl"}
        job = {"engine": "maa", "tasks": [{"type": "Infrast", "params": {"mode": 0}}]}
        button = "InfrastDormDoubleConfirmButton"
        version = "v6.17.5"
        rule = _pc_rules(cfg, job, version)[button]
        self.assertEqual((rule["action"], rule["next"]), ("DoNothing", []))
        event = {"taskchain": "Infrast", "subtask": "ProcessTask", "details": {"task": button}}
        with redirect_stdout(io.StringIO()):
            self.assertIn("staffing conflict", _maa_event(20001, json.dumps(event), set()))
            self.assertIsNone(_maa_event(20001, json.dumps(event)))
            event["taskchain"] = "Custom"
            self.assertIsNone(_maa_event(20001, json.dumps(event), set()))
        self.assertNotIn(button, _pc_rules({"maa_backend": "adb"}, job, version))
        job["tasks"].append({"type": "Infrast", "params": {"mode": 10000}})
        self.assertNotIn(button, _pc_rules(cfg, job, version))
        self.assertNotIn("InfrastBottomLeftTab", _pc_rules(cfg, job, version))

    def test_production_filter_requires_the_selected_label_before_returning(self):
        job = {"engine": "maa", "tasks": [{"type": "Infrast", "params": {"mode": 0}}]}
        rules = _pc_rules({"maa_backend": "x11"}, job, "v6.17.5")
        entries = rules["InfrastBottomLeftTab"]["next"]
        self.assertEqual(entries[-1], "Stop")
        for room in ("Mfg", "Trade"):
            task = f"InfrastAddOperator{room}Aggressive"
            self.assertIn(task, entries)
            self.assertEqual(rules[task]["next"], ["CloudIdle", "CloudFilter"])
        self.assertEqual(rules["CloudFilter"]["next"], ["CloudPickIdle"])
        self.assertEqual(rules["CloudPickIdle"]["next"], ["CloudIdle"])
        self.assertEqual(rules["CloudIdle"]["text"], ["未进驻"])
        self.assertEqual(rules["CloudIdle"]["action"], "DoNothing")
        self.assertEqual(rules["CloudIdle"]["next"], ["CloudLeaveList"])
        self.assertEqual(rules["CloudLeaveList"]["next"], ["Stop"])
        self.assertEqual(rules["CloudLeaveList"]["onErrorNext"], [])

    @unittest.skipUnless(Image, "Pillow required")
    def test_sort_template_is_temporary_and_preserves_custom_installations(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            overlay = root / "overlay"
            (overlay / "resource").mkdir(parents=True)
            name = "InfrastOperListTabWorkStatusUnClicked"
            src = root / "resource/template/InfrastPic/Filter" / f"{name}.png"
            src.parent.mkdir(parents=True)
            rules = {}
            _pc_infrast_templates(root, overlay, rules)
            self.assertFalse(rules)
            Image.new("RGB", (64, 22)).save(src)
            _pc_infrast_templates(root, overlay, rules)
            self.assertFalse(rules)
            Image.new("RGB", (58, 19)).save(src)
            original = src.read_bytes()
            _pc_infrast_templates(root, overlay, rules)
            self.assertEqual(src.read_bytes(), original)
            self.assertEqual(rules[name]["template"][0], src.name)
            self.assertEqual(rules[name]["templThreshold"], [0.7, 0.9])
            x, y, w, h = rules[name]["roi"]
            for left in (588, 682):
                self.assertTrue(x <= left and left + 54 <= x + w and y <= 30 and 48 <= y + h)
            target = overlay / "resource/template" / rules[name]["template"][1]
            with Image.open(target) as output:
                self.assertEqual(output.size, (54, 18))

    @unittest.skipUnless(Image, "Pillow required")
    def test_production_labels_keep_native_threshold_and_click_offset(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            overlay = root / "overlay"
            (overlay / "resource").mkdir(parents=True)
            src = root / "resource/template/InfrastPic/AddOperator"
            src.mkdir(parents=True)
            rules = {}
            for room, source, expected in (
                ("Mfg", (312, 41), (296, 39)),
                ("Trade", (311, 43), (292, 40)),
            ):
                label = f"AddOperator{room}Aggressive"
                file = src / f"{label}.png"
                Image.new("RGB", source).save(file)
                _pc_infrast_templates(root, overlay, rules)
                rule = rules[f"Infrast{label}"]
                self.assertEqual(set(rule), {"template", "templThreshold"})
                self.assertEqual(rule["templThreshold"], [0.8, 0.9])
                self.assertEqual(rule["template"][0], file.name)
                with Image.open(overlay / "resource/template" / rule["template"][1]) as image:
                    self.assertEqual(image.size, expected)
                with Image.open(file) as image:
                    self.assertEqual(image.size, source)

    def test_local_desktop_selection_and_shifted_base_entrance(self):
        cfg = {"maa_backend": "x11"}
        job = {"engine": "maa", "tasks": [{"type": "Infrast"}]}
        version = "v6.17.5"
        rules = _pc_rules(cfg, job, version)
        self.assertNotIn("FightBegin", rules)
        x, y, w, h = rules["InfrastDefault"]["roi"]
        self.assertTrue(x <= 927 and y <= 566 and x + w >= 1012 and y + h >= 641)
        self.assertEqual(rules["Infrast-Entry"]["onErrorNext"], [])
        self.assertFalse(_pc_rules(cfg, job, "other"))
        self.assertFalse(_pc_rules(cfg, {"engine": "inspect"}, version))
        job["tasks"].append({"type": "Fight"})
        self.assertIn("FightBegin", _pc_rules({"maa_backend": "rrwl"}, job, version))
        cfg["maa_pc_guard"] = False
        self.assertFalse(_pc_rules(cfg, job, version))
        cfg["maa_pc_guard"] = True
        self.assertIn("FightBegin", _pc_rules(cfg, job, "other"))
        cfg["maa_backend"] = "adb"
        self.assertFalse(_pc_rules(cfg, job, version))

    def test_start_requires_positive_confirmation(self):
        rules = _pc_fight_rules()
        entries = rules["FightBegin"]["next"]
        self.assertNotIn("Fight@StartButton1", entries)
        self.assertLess(entries.index("Fight@CloudChecked"), entries.index("Fight@CloudEnable"))
        self.assertEqual(rules["CloudEnable"]["next"], ["CloudChecked"])
        self.assertEqual(rules["CloudChecked"]["template"], "UsePrtsSuccess.png")
        self.assertEqual(rules["CloudChecked"]["next"], ["StartButton1"])
        self.assertEqual(rules["FightMissionFailed"]["action"], "DoNothing")
        self.assertEqual(rules["FightMissionFailed"]["next"], ["Stop"])

    def test_repeat_requires_a_positive_marker_and_never_toggles_after_settlement(self):
        rules = _pc_fight_rules()
        self.assertEqual(
            rules["PreStartCheck"]["next"],
            ["SR-TarotClose", "UsePrts-AnnihilationSuccess", "CloudChecked", "CloudRepeatStop"],
        )
        self.assertEqual(rules["SR-TarotClose"]["next"], ["PreStartCheck"])
        self.assertEqual(rules["CloudRepeatStop"]["action"], "Stop")
        self.assertEqual(rules["PrtsErrorConfirm"]["next"], ["Stop"])

    def test_confirm_button_alone_is_insufficient(self):
        rules = _pc_fight_rules()
        card = rules["AnnihilationConfirm"]
        self.assertEqual(card["text"], ["常态事务代理卡"])
        self.assertEqual(card["action"], "DoNothing")
        confirm = rules[card["sub"][0]]
        self.assertEqual(confirm["text"], ["确认使用"])
        self.assertEqual(confirm["action"], "ClickSelf")


class ClassicResult(unittest.TestCase):
    def run_daily(self, fail=False, defeat=None, active=False):
        core = Mock()
        core.AsstRunning.return_value = False
        core.AsstGetVersion.return_value = b"fixture"
        calls = []

        def start(instance):
            callback = core.AsstCreateEx.call_args.args[0]
            calls.append("start")
            if defeat and b"Fight" in calls:
                event = dict(taskchain="Fight", subtask="ProcessTask", details=dict(task=defeat))
                if active:
                    core.AsstRunning.side_effect = [True, True, False]
                    callback(20001, json.dumps(event).encode(), None)
                    return True
                callback(20002, json.dumps(event).encode(), None)
            callback(10000 if fail else 10002, b"{}", None)
            callback(3, b"{}", None)
            return True

        core.AsstStart.side_effect = start
        core.AsstAppendTask.side_effect = lambda _, name, params: calls.append(name) or 1
        steps = ["StartUp", "Fight", "Fight", "Award"]
        cfg = dict(maa=".", serial="fixture", maa_tasks=steps)
        job = dict(engine="maa", tasks=[{"type": name} for name in steps])
        with patch("workers.classic.C.CDLL", return_value=core), redirect_stdout(io.StringIO()):
            if fail:
                with self.assertRaisesRegex(RuntimeError, "No further steps were sent"):
                    classic(cfg, job)
            elif defeat:
                with self.assertRaisesRegex(RuntimeError, "Battle failed"):
                    classic(cfg, job)
            else:
                classic(cfg, job)
        core.AsstDestroy.assert_called_once()
        if active:
            core.AsstStop.assert_called_once_with(core.AsstCreateEx.return_value)
        return calls

    def test_wakeup_error_even_with_completion_keeps_battles_out_of_queue(self):
        self.assertEqual(self.run_daily(True), [b"StartUp", "start"])

    def test_each_success_releases_one_step_in_order(self):
        self.assertEqual(
            self.run_daily(),
            [b"StartUp", "start", b"Fight", "start", b"Fight", "start", b"Award", "start"],
        )

    def test_defeat_overrides_success_and_blocks_the_second_battle(self):
        for defeat in ("FightMissionFailed", "FightMissionFailedAndStop"):
            self.assertEqual(
                self.run_daily(defeat=defeat), [b"StartUp", "start", b"Fight", "start"]
            )

    def test_loss_of_proxy_after_settlement_only_succeeds_at_verified_limit(self):
        def step(state, task, code=20001, **fields):
            details = dict(task=task, **fields)
            event = dict(taskchain="Fight", subtask="ProcessTask", details=details)
            return _maa_event(code, json.dumps(event), pc_fight=state)

        for count, limit in ((1, 2), (0, 0), (True, 1), (1, "1"), (None, None)):
            state = {}
            step(state, "StartButton1", 20002, exec_times=count, max_times=limit)
            self.assertIn("Auto-Deploy indicator was not confirmed", step(state, "CloudRepeatStop"))
        state = {}
        step(state, "StartButton1", 20002, exec_times=1, max_times=1)
        self.assertIsNone(step(state, "CloudRepeatStop"))
        self.assertIn("Auto-Deploy error", step(state, "PrtsErrorConfirm"))
        self.assertIsNone(step(None, "PrtsErrorConfirm"))

    def test_stop_running_core_on_defeat_before_it_can_retry(self):
        self.assertEqual(
            self.run_daily(defeat="FightMissionFailed", active=True),
            [b"StartUp", "start", b"Fight", "start"],
        )
