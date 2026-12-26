"""Optional MaaCore v6.17.5 regression checks against a memory-only window."""

import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import Mock

import numpy as np
from PIL import Image


def check(install, case):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from workers import classic as core
    from workers.playtools import PlayTools
    from workers.viewport import MaaViewport

    templates = install / "resource/template"
    screen = Image.new("RGBA", (1280, 720), "#414141")
    if case in ("scale", "covered"):
        for name, pos in (
            ("Terminal", (920, 145)),
            ("Task", (738, 554)),
            ("EnterInfrast", (950, 571)),
        ):
            with Image.open(templates / "UiTheme/Default" / f"{name}.png") as label:
                screen.paste(label.resize(tuple(round(s * 0.9) for s in label.size)), pos)
        expected, task = "90%", "StartUp"
        params = {"client_type": "Official", "start_game_enabled": False}
    elif case == "conflict":
        with Image.open(next(templates.rglob("InfrastOperConflictConfirm.png"))) as tile:
            screen.paste(tile, (1255 - tile.width, 701 - tile.height))
        expected, task, params = "staffing conflict", "Infrast", {"mode": 0, "facility": ["Mfg"]}
    elif case == "proxy":
        with Image.open(templates / "Battle/BattleFlag/PrtsErrorConfirm.png") as tile:
            screen.paste(tile, (125, 170))
        expected, task, params = "Auto-Deploy error", "Fight", {"stage": "", "times": 1}
    else:
        expected, task, params = "Battle failed", "Fight", {"stage": "", "times": 2}

    production_rules = core._pc_rules

    def start_at_guard(*args):
        # Skip navigation. Keep production actions, callbacks and stop logic.
        rules = production_rules(*args)
        if case == "conflict":
            rules["InfrastBegin"] = {"next": ["InfrastDormDoubleConfirmButton"]}
        if case == "defeat":
            rules["FightBegin"] = {"next": ["Fight@FightMissionFailed"]}
            rules["FightMissionFailed"]["algorithm"] = "JustReturn"
        return rules

    window = Mock()
    window.capture.return_value = np.asarray(screen)
    if case == "covered":
        # An announcement blocks the first capture and PlayTools handshake.
        captures = iter([np.zeros_like(window.capture.return_value)] * 3)
        window.capture.side_effect = lambda: next(captures, window.capture.return_value)
    window.motion.side_effect = window.press.side_effect = AssertionError("unexpected input")
    core._pc_rules = start_at_guard
    core.Display = lambda cfg: window
    core.PlayTools = PlayTools
    core.MaaViewport = MaaViewport
    cfg = dict(maa=str(install), maa_tasks=[task], maa_backend="rrwl")
    try:
        core.classic(cfg, dict(engine="maa", tasks=[dict(type=task, params=params)]))
    except RuntimeError as error:
        assert expected in str(error), error
    else:
        raise AssertionError(f"missing guard for {case}")
    window.motion.assert_not_called()
    window.press.assert_not_called()
    print(f"{case} stopped without input")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        install = str(Path(os.environ["MAA_ROOT"]).resolve())
        for case in ("scale", "covered", "conflict", "defeat", "proxy"):
            with tempfile.TemporaryDirectory() as cwd:
                subprocess.run(
                    [sys.executable, "-I", "-B", str(Path(__file__).resolve()), install, case],
                    cwd=cwd,
                    check=True,
                    timeout=40,
                )
    else:
        check(Path(sys.argv[1]), sys.argv[2])
