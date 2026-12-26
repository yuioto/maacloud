"""MaaCore ABI adapter. All device and window bindings come from local policy."""

import ctypes as C
import json
import os
import tempfile
import threading
from contextlib import ExitStack
from pathlib import Path
from typing import TYPE_CHECKING

if __package__:  # The embedded worker already contains this module.
    from .staffing import report_production

if TYPE_CHECKING:
    from workers.display import Display
    from workers.playtools import PlayTools
    from workers.viewport import MaaViewport
    from workers.x11 import X11Window


_MAA_CHAINS = frozenset(
    "StartUp CloseDown Fight Mall Recruit Infrast Award Roguelike Copilot SSSCopilot "
    "ParadoxCopilot Depot OperBox Reclamation Custom SingleStep VideoRecognition Debug".split()
)
_MAA_STATES = {10000: "failed", 10001: "started", 10002: "completed", 10004: "stopped"}
_MAA_FACILITIES = "Mfg Trade Power Control Reception Office Dorm Processing Training".split()
_MAA_STEPS = {
    ("Fight", "CloudEnable"): "clicked Auto-Deploy",
    ("Fight", "CloudChecked"): "detected the Auto-Deploy check mark",
    ("Fight", "UsePrts-AnnihilationSuccess"): "detected the Annihilation skip indicator",
    ("Fight", "CloudConfirm"): "clicked Confirm to use the proxy ticket",
    ("Fight", "StoneConfirm"): "completed the Originium confirmation step",
    ("Mall", "StartToVisit"): "clicked Visit Friends",
    ("Mall", "VisitLimited"): "detected the visit limit message",
    ("Mall", "CollectCredit"): "clicked Collect Credit",
    ("Award", "DailyTask"): "clicked Daily Missions",
    ("Award", "WeeklyTask"): "clicked Weekly Missions",
    ("Award", "ReceiveAward"): "clicked Collect All",
}


def _maa_event(code, raw, pending_rooms=None, pc_fight=None):
    """Log bounded summaries and return any observed in-game failure."""
    if code in (0, 1, 3) or code in _MAA_STATES:
        print("MaaCore event", code)
    if code not in _MAA_STATES and code not in (20001, 20002, 20003):
        return
    try:
        event = json.loads(raw)
    except (TypeError, ValueError, RecursionError):
        return
    if not isinstance(event, dict):
        return
    chain = event.get("taskchain")
    if not isinstance(chain, str) or chain not in _MAA_CHAINS:
        return
    if code in _MAA_STATES:
        if chain == "Infrast" and pending_rooms is not None:
            if code == 10001:
                pending_rooms.clear()
            if code == 10002 and pending_rooms:
                for room, index in sorted(pending_rooms):
                    print("MaaCore Infrast", room, index + 1, "received no shift confirmation")
                return "A production facility is missing shift confirmation. Check the base overview"
        print("MaaCore", chain, _MAA_STATES[code])
        return
    data = event.get("details")
    if not isinstance(data, dict):
        return
    if code in (20001, 20002):
        sub = event.get("subtask")
        task = data.get("task")
        if (
            pending_rooms is not None
            and chain == "Infrast"
            and sub == "ProcessTask"
            and task == "InfrastDormDoubleConfirmButton"
        ):
            print("MaaCore Infrast blocked a second confirmation due to a staffing conflict")
            return "A staffing conflict stopped the shift change. Check the base before continuing"
        if chain == "Fight" and sub == "ProcessTask":
            if task in ("FightMissionFailed", "FightMissionFailedAndStop"):
                print("MaaCore Fight Battle failed")
                return "Battle failed. Check Auto-Deploy and the battle log"
            if pc_fight is not None:
                if code == 20002 and task == "StartButton1":
                    count, limit = data.get("exec_times"), data.get("max_times")
                    pc_fight["at_limit"] = (
                        type(count) is int and type(limit) is int and count == limit > 0
                    )
                if task == "PrtsErrorConfirm":
                    return "Auto-Deploy error. Check the battle status"
                if task == "CloudRepeatStop" and not pc_fight.get("at_limit"):
                    return "Auto-Deploy indicator was not confirmed after battle. Further battles stopped"
        if code != 20002:
            return
        if sub == "ProcessTask" and isinstance(task, str):
            if label := _MAA_STEPS.get((chain, task)):
                print("MaaCore", chain, label)
        facility = data.get("facility")
        if chain == "Infrast" and facility in _MAA_FACILITIES and sub == f"Infrast{facility}Task":
            print("MaaCore Infrast", facility, "completed the facility step")
    elif chain == "Infrast":
        facility, index = data.get("facility"), data.get("index")
        if facility not in _MAA_FACILITIES or type(index) is not int or not 0 <= index < 99:
            return
        if event.get("subtask") != f"Infrast{facility}Task":
            return
        track = pending_rooms is not None and facility in ("Mfg", "Trade")
        if event.get("what") == "EnterFacility":
            if track:
                pending_rooms.add((facility, index))
            print("MaaCore Infrast", facility, index + 1, "entered the facility")
        elif event.get("what") == "InfrastConfirmButton":
            if track:
                pending_rooms.discard((facility, index))
            print("MaaCore Infrast", facility, index + 1, "completed the shift confirmation step")
    elif chain == "Fight" and event.get("what") == "SanityBeforeStage":
        current, limit = data.get("current_sanity"), data.get("max_sanity")
        if (
            type(current) is int
            and type(limit) is int
            and 0 <= current <= 9999
            and 1 <= limit <= 999
        ):
            print(f"MaaCore Fight Sanity before battle {current}/{limit}")
    elif chain == "Fight" and event.get("what") == "UseMedicine":
        count = data.get("count")
        if type(count) is int and 0 < count <= 9999:
            print("MaaCore Fight Sanity potions used", count)
    elif chain == "Fight" and event.get("what") == "StageDrops":
        times = data.get("cur_times")
        if type(times) is int and 0 < times <= 99:
            print("MaaCore Fight battles completed in this batch", times)
        weekly = data.get("annihilation_weekly_process")
        if isinstance(weekly, list) and len(weekly) == 2:
            current, limit = weekly
            if (
                type(current) is int
                and type(limit) is int
                and 0 <= current <= limit
                and 0 < limit <= 9999
            ):
                suffix = " limit reached" if current == limit else ""
                print(f"MaaCore Fight weekly Annihilation progress {current}/{limit}{suffix}")


def classic(cfg, job):
    with ExitStack() as stack:
        _classic(cfg, job, stack)


def _pc_fight_rules():
    # Desktop text can miss the Android templates even at 100% UI scale.
    # Never fall through from an unmatched checkbox to StartButton1.
    stop = {"action": "DoNothing", "postDelay": 1500, "next": ["Stop"], "onErrorNext": []}
    return {
        "FightBegin": {
            "next": [
                "Fight@UsePrts-AnnihilationSuccess",
                "Fight@UsePrts-Annihilation",
                "Fight@CloudChecked",
                "Fight@CloudEnable",
                "Fight@PRTS#next",
            ]
        },
        # Settlement takes a separate path back to the stage. Don't toggle
        # anything here, since the engine may already have reached its cap.
        "PreStartCheck": {
            "next": [
                "SR-TarotClose",
                "UsePrts-AnnihilationSuccess",
                "CloudChecked",
                "CloudRepeatStop",
            ]
        },
        "SR-TarotClose": {"next": ["PreStartCheck"]},
        "CloudRepeatStop": {"algorithm": "JustReturn", "action": "Stop"},
        # Leave failures visible until the supervisor stops the native loop.
        "FightMissionFailed": stop,
        "PrtsErrorConfirm": stop.copy(),
        "CloudChecked": {
            "template": "UsePrtsSuccess.png",
            "roi": [985, 523, 159, 165],
            "next": ["StartButton1"],
        },
        "CloudEnable": {
            "algorithm": "OcrDetect",
            "text": ["代理指挥"],
            "roi": [1098, 558, 171, 63],
            "action": "ClickSelf",
            "postDelay": 500,
            "next": ["CloudChecked"],
        },
        "AnnihilationConfirm": {
            "algorithm": "OcrDetect",
            "text": ["常态事务代理卡"],
            "action": "DoNothing",
            "roi": [914, 391, 332, 92],
            "sub": ["CloudConfirm"],
        },
        "CloudConfirm": {
            "algorithm": "OcrDetect",
            "text": ["确认使用"],
            "action": "ClickSelf",
            "roi": [1030, 611, 228, 92],
        },
    }


def _pc_production_filter():
    # The filter persists across rooms. Open the roster once before the
    # production loop, check "not stationed", then return without submitting.
    def label(text, area, next_task, click=True):
        return {
            "algorithm": "OcrDetect",
            "text": [text],
            "roi": area,
            "action": "ClickSelf" if click else "DoNothing",
            "postDelay": 600 if click else 0,
            "next": [next_task],
        }

    top = [1054, 16, 132, 50]
    entries = ["InfrastAddOperatorMfgAggressive", "InfrastAddOperatorTradeAggressive"]
    rules = {
        # Reception also visits this tab but has no production roster heading.
        "InfrastBottomLeftTab": {"next": [*entries, "Stop"]},
        "CloudIdle": label("未进驻", top, "CloudLeaveList", False),
        "CloudFilter": label("进驻状态", top, "CloudPickIdle"),
        "CloudPickIdle": label("未进驻", [1054, 161, 132, 64], "CloudIdle"),
        "CloudLeaveList": {
            "baseTask": "ReturnButton",
            "template": ["Return.png", "Return-White.png"],
            "next": ["Stop"],
            "onErrorNext": [],
            "postDelay": 1200,
        },
    }
    for entry in entries:
        rules[entry] = {
            "action": "ClickSelf",
            "next": ["CloudIdle", "CloudFilter"],
        }
    return rules


def _pc_enabled(cfg, version):
    return (
        cfg.get("maa_backend") in ("rrwl", "x11")
        and cfg.get("maa_pc_guard", version == "v6.17.5") is True
    )


def _pc_home_scale(frame, resources):
    """Recognize the two tested PC layouts. Abstain on unrelated screens."""
    import numpy as np
    from PIL import Image

    def reduced(image, scale=1.0):
        size = tuple(round(length * scale / 3) for length in image.size)
        return np.asarray(
            image.convert("L").resize(size, Image.Resampling.BILINEAR), dtype=np.int16
        )

    def distance(region, label):
        windows = np.lib.stride_tricks.sliding_window_view(region, label.shape)
        return np.abs(windows - label).mean(axis=(-1, -2)).min()

    home = Image.fromarray(frame)
    votes = []
    for name, size, box in (
        ("Terminal", (138, 80), (836, 78, 1130, 276)),
        ("Task", (90, 85), (646, 458, 978, 682)),
        ("EnterInfrast", (85, 75), (851, 476, 1169, 701)),
    ):
        path = resources / "resource/template/UiTheme/Default" / f"{name}.png"
        if not path.is_file():
            continue
        with Image.open(path) as label:
            if label.size != size:
                continue
            region = reduced(home.crop(box))
            small = distance(region, reduced(label, 0.91))
            normal = distance(region, reduced(label))
        # High-contrast text can incur a large error after subpixel shifts.
        # Require both a close match and a clear lead over the other scale.
        best, other = sorted((small, normal))
        if best < 35 and other - best > max(6, other * 0.2):
            votes.append(90 if small < normal else 100)
    if len(votes) >= 2 and len(set(votes)) == 1:
        return votes[0]


def _pc_rules(cfg, job, version):
    if job["engine"] != "maa" or not _pc_enabled(cfg, version):
        return {}
    tasks = {t["type"] for t in job["tasks"]}
    rules = _pc_fight_rules() if "Fight" in tasks else {}
    if "Award" in tasks:
        # A missed inactive tab otherwise causes ten blind taps on the daily page.
        rules["DailyTask"] = {
            "algorithm": "OcrDetect",
            "text": ["日常任务"],
            "roi": [466, 10, 213, 60],
            "rectMove": [0, 0, 0, 0],
            "action": "ClickSelf",
            "postDelay": 900,
            "next": ["ReceiveAward", "WeeklyTask"],
        }
        rules["WeeklyTask"] = {
            "algorithm": "OcrDetect",
            "text": ["周常任务"],
            "roi": [650, 10, 260, 60],
            "action": "ClickSelf",
            "postDelay": 900,
            "next": ["ReceiveAward", "Stop"],
        }
        rules["CloseTaskAwardDouble"] = {"next": ["AwardFinished", "WeeklyTask"]}
    if "Infrast" in tasks:
        # Home-screen parallax can put the left edge outside the default ROI.
        # If recognition still fails, don't fall back to changing the theme.
        rules["InfrastDefault"] = {"roi": [880, 520, 300, 200]}
        rules["Infrast-Entry"] = {"onErrorNext": []}
        # The overlay is shared across the queue. Leave custom plans alone.
        if all(
            t.get("params", {}).get("mode") == 0 for t in job["tasks"] if t["type"] == "Infrast"
        ):
            # Do not allow the core to move operators away from earlier rooms.
            # Give the callback time to abort before the next room is entered.
            rules["InfrastDormDoubleConfirmButton"] = {
                "action": "DoNothing",
                "next": [],
                "postDelay": 1500,
            }
            rules.update(_pc_production_filter())
    return rules


def _pc_infrast_templates(resources, overlay, rules):
    # At 100% the PC client still draws some labels smaller than the templates.
    # Keep the installed image first and require a closer match for the variant.
    from PIL import Image

    def variant(relative, expected, size, filename):
        original = resources / "resource/template/InfrastPic" / relative
        if not original.is_file():
            return
        with Image.open(original) as image:
            if image.size != expected:
                return
            target = overlay / "resource/template" / filename
            target.parent.mkdir(exist_ok=True)
            image.resize(size, Image.Resampling.BILINEAR).save(target)
        return [original.name, target.name]

    name = "InfrastOperListTabWorkStatusUnClicked"
    if images := variant(f"Filter/{name}.png", (58, 19), (54, 18), "PcWorkStatus.png"):
        rules[name] = {
            "template": images,
            "templThreshold": [0.7, 0.9],
            # The efficiency column shifts this tab left in production rooms.
            "roi": [548, 20, 226, 44],
        }

    # The production room loop silently skips a room if this heading is absent.
    for room, expected, size in (("Mfg", (312, 41), (296, 39)), ("Trade", (311, 43), (292, 40))):
        label = f"AddOperator{room}Aggressive"
        if images := variant(f"AddOperator/{label}.png", expected, size, f"Pc{label}.png"):
            rules.setdefault(f"Infrast{label}", {}).update(
                template=images, templThreshold=[0.8, 0.9]
            )

    if images := variant(
        "Product/InfrastMfgDogFoodFlag.png", (106, 41), (103, 40), "PcCombatRecord.png"
    ):
        rules["InfrastFlagCombatRecord"] = {"template": images, "templThreshold": [0.8, 0.9]}


def _classic(cfg, job, stack):
    root = Path(cfg["maa"]).resolve()
    if os.name == "nt":
        _dll_path = os.add_dll_directory(str(root))
    core = C.CDLL(str(root / ("MaaCore.dll" if os.name == "nt" else "libMaaCore.so")))
    text, handle, boolean, integer = C.c_char_p, C.c_void_p, C.c_uint8, C.c_int32
    callback = C.CFUNCTYPE(None, integer, text, handle)

    def api(name, result, *args):
        fn = getattr(core, "Asst" + name)
        fn.restype, fn.argtypes = result, list(args)
        return fn

    failures = []
    completed = threading.Event()
    pending_rooms = None
    pc_fight = None
    halt = threading.Event()

    @callback
    def event(code, details, _):
        reason = _maa_event(code, details, pending_rooms, pc_fight)
        if reason and not halt.is_set():
            failures.append(reason)
            halt.set()
        if code in (0, 1, 10000, 10004):
            failures.append("MaaCore did not report success")
        if code == 3:
            completed.set()

    version = api("GetVersion", text)().decode()
    print("MaaCore", version)
    if not api("SetUserDir", boolean, text)(os.fsencode(Path.cwd())):
        raise RuntimeError("MaaCore user directory")
    # MaaCore expects the parent of resource/. Some packages keep libraries
    # and data in separate directories, e.g. lib/ and share/maa/.
    resources = Path(cfg.get("maa_resource_root", root)).resolve()
    load = api("LoadResource", boolean, text)
    if not load(os.fsencode(resources)):
        raise RuntimeError("MaaCore resources")
    if rules := _pc_rules(cfg, job, version):
        if "InfrastDormDoubleConfirmButton" in rules:
            pending_rooms = set()
        if "FightBegin" in rules:
            pc_fight = {}
        scratch = tempfile.TemporaryDirectory(dir=os.environ.get("MAACLOUD_PC_TMP"))
        overlay = Path(stack.enter_context(scratch))
        (overlay / "resource").mkdir()
        if "InfrastDefault" in rules:
            _pc_infrast_templates(resources, overlay, rules)
        (overlay / "resource/tasks.json").write_text(json.dumps(rules), encoding="utf8")
        if not load(os.fsencode(overlay)):
            raise RuntimeError("Failed to load MaaCore PC recognition rules")
        print("MaaCore PC recognition rules enabled")
    instance = api("CreateEx", handle, callback, handle)(event, None)
    if not instance:
        raise RuntimeError("MaaCore create")
    stop = api("Stop", boolean, handle)
    running = api("Running", boolean, handle)
    try:
        inspect = job["engine"] == "inspect"
        if inspect and job.get("target") == "maa":
            print("MaaCore resources ready")
            return
        tasks = [] if inspect else job["tasks"]
        if not inspect and (not tasks or any(t["type"] not in cfg["maa_tasks"] for t in tasks)):
            raise ValueError("task outside local policy")
        backend = cfg.get("maa_backend", "adb")
        bridge = None
        if backend in ("rrwl", "x11"):
            source = X11Window(cfg) if backend == "x11" else Display(cfg)
            stack.callback(source.close)
            if backend == "x11" and not inspect and not source.input:
                raise PermissionError("X11 input disabled by local policy")
            if backend == "rrwl" and not inspect:
                source.guard_input()
            view = MaaViewport(source, allow_input=not inspect)
            bridge = PlayTools(view)

            def check_scale(frame):
                scale = _pc_home_scale(frame, resources)
                if scale == 90:
                    tip = "Home screen UI scale appears to be 90%. Set UI scale to 100% in Settings > Game"
                    print("MaaCore", tip)
                    if not inspect:
                        raise RuntimeError(tip)
                elif scale == 100:
                    print("MaaCore detected 100% UI scale on the home screen")
                    bridge.check_frame = None
                return scale

            if _pc_enabled(cfg, version) and (inspect or any(t["type"] != "Custom" for t in tasks)):
                # Login notices can obscure the home screen until StartUp clears them.
                if check_scale(view.capture()) is None:
                    if inspect:
                        report_production(view.capture)
                    elif tasks[0]["type"] == "StartUp":
                        bridge.check_frame = check_scale
            address = stack.enter_context(bridge)
            mode = "MacPlayTools"
            args = b"", address.encode(), b"MacBGR"
        elif backend == "adb" and not inspect:
            mode = cfg.get("maa_touch_mode", "adb")
            if mode not in ("adb", "minitouch", "maatouch", "MaaFwAdb"):
                raise ValueError("unknown local MaaCore touch mode")
            args = (
                os.fsencode(cfg.get("adb", "adb")),
                cfg["serial"].encode(),
                cfg.get("adb_config", "General").encode(),
            )
        else:
            raise ValueError("invalid MaaCore backend or probe")
        if not api("SetInstanceOption", boolean, handle, integer, text)(instance, 2, mode.encode()):
            raise RuntimeError("MaaCore touch mode unavailable")
        connect = api("Connect", boolean, handle, text, text, text)
        connected = connect(instance, *args)
        if bridge and bridge.error:
            raise bridge.error
        if not connected:
            raise RuntimeError(f"{backend} connection failed")
        if inspect:
            length = MaaViewport.width * MaaViewport.height * 3
            buf = C.create_string_buffer(length)
            image = api("GetImageBgr", C.c_uint64, handle, handle, C.c_uint64)
            if image(instance, buf, length) != length:
                raise RuntimeError("MaaCore window capture failed")
            print("MaaCore window ready", backend, "1280x720")
            return
        append = api("AppendTask", integer, handle, text, text)
        start = api("Start", boolean, handle)
        # The native queue can keep running after a failed task. Verify one
        # result before handing over the next step, including a second battle.
        for t in tasks:
            completed.clear()
            if pc_fight is not None:
                pc_fight.clear()
            params = json.dumps(t.get("params", {})).encode()
            if not append(instance, t["type"].encode(), params):
                raise ValueError("MaaCore rejected task")
            if not start(instance):
                raise RuntimeError("MaaCore start")
            while running(instance):
                if halt.wait(timeout=0.2):
                    raise RuntimeError(failures[0])
                if bridge and bridge.error:
                    raise bridge.error
            if bridge:
                bridge.check_frame = None
                if bridge.error:
                    raise bridge.error
            # AllTasksCompleted can arrive after Running changes to false.
            if not completed.wait(timeout=2) or failures:
                if t["type"] == "StartUp":
                    raise RuntimeError("Startup failed. Check the login status and pop-ups. No further steps were sent")
                raise RuntimeError(failures[0] if failures else "MaaCore did not report success")
            if t["type"] == "Infrast" and pending_rooms is not None:
                if not report_production(view.capture):
                    print("MaaCore could not verify staffing. Check the production rooms")
    finally:
        if running(instance):
            stop(instance)
        api("Destroy", None, handle)(instance)
