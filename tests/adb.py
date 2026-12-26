"""Run native engine tasks against a synthetic 720p ADB device."""

import json
import os
import shutil
import tempfile
from pathlib import Path

from engines import root, worker


def setup(temp):
    adb = temp / "adb"
    shutil.copyfile(root / "tests/fake_adb.py", adb)
    adb.chmod(0o700)
    pi = json.loads((root / "tests/fixture/interface.json").read_text())
    pi["controller"] = [{"type": "Adb", "name": "ADB"}]
    pi["resource"][0]["path"] = [str(root / "tests/fixture/resource")]
    (temp / "interface.json").write_text(json.dumps(pi))
    return {
        "project": str(temp),
        "adb": str(adb),
        "serial": "fixture",
        "controller": "ADB",
        "adb_input": "AdbShell",
        "adb_capture": "Encode",
        "wait_ready_seconds": 5,
    }


def test(temp):
    cfg = setup(temp)
    if maa := os.environ.get("MAA_ROOT"):
        cfg.update(maa=maa, maa_tasks=["Custom"])
        # A JustReturn / DoNothing task in MaaCore v6.17.5.
        task = {"type": "Custom", "params": {"task_names": ["AwardCheckSkip"]}}
        worker(temp, cfg, {"engine": "maa", "tasks": [task]})
        assert "screencap" in (temp / "commands").read_text()
    worker(temp, cfg, {"engine": "maafw", "tasks": [{"name": "Click"}]})
    commands = (temp / "commands").read_text()
    assert "-s fixture shell getprop sys.boot_completed" in commands
    assert "exec-out screencap -p" in commands
    assert "shell input tap 15 15" in commands
    assert " push " not in commands
    print("fixture ADB passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        test(Path(d))
