"""Optional local engine integration, uses an isolated test window only."""

import json
import os
import shutil
import signal
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

root = Path(__file__).resolve().parents[1]
script = "\n".join(
    (root / f"workers/{name}.py").read_text()
    for name in (
        "x11",
        "display",
        "viewport",
        "playtools",
        "staffing",
        "classic",
        "pi",
        "framework",
        "run",
    )
)


def worker(cwd, cfg, job):
    result = sp.run(
        [sys.executable, "-I", "-u", "-c", script],
        cwd=cwd,
        input=json.dumps({"local": cfg, "job": job}).encode(),
        timeout=45,
    )
    assert result.returncode == 0, f"engine exited with status {result.returncode}"


def interrupted_input(directory, cfg):
    # The session owner disappears without a finally block. The compositor
    # must release both the modifier and the pointer grab.
    hold = (
        (root / "workers/display.py").read_text()
        + """
import sys
display = Display(json.load(sys.stdin))
display.motion(15, 15)
display.press("button", 272, True)
display.press("key", 42, True)
os.kill(os.getpid(), 9)
"""
    )
    result = sp.run(
        [sys.executable, "-I", "-c", hold],
        cwd=directory,
        input=json.dumps(cfg).encode(),
        timeout=10,
    )
    assert result.returncode == -signal.SIGKILL
    sys.path.insert(0, str(root))
    from workers.display import Display

    owner = Display(cfg)
    try:
        owner.motion(15, 15)
        observer = Display(cfg)
        try:
            assert observer.mapped()  # Viewing does not claim the input guard.
            try:
                observer.guard_input()
            except RuntimeError as error:
                assert "window input is busy" in str(error)
            else:
                raise AssertionError("two controllers acquired the same window")
        finally:
            observer.close()
        owner.press("key", 42, True)
        owner.press("button", 272, True)
    finally:
        owner.close()
    print("abrupt input disconnect passed")


def test_windows(directory):
    rrwl = Path(os.getenv("RRWL_BIN", root.parent / "rrwl/target/release/rrwl")).resolve()
    env = dict(
        os.environ,
        XDG_RUNTIME_DIR=directory,
        RRWL_INSTANCE="check",
        WAYLAND_DISPLAY="wayland-rrwl-check",
        RRWL_LAYOUT="fullscreen",
        GDK_BACKEND="wayland",
        GSK_RENDERER="cairo",
    )
    for key in ("RRWL_SOCKET", "RRWL_9P_SOCKET", "WAYLAND_SOCKET", "DISPLAY"):
        env.pop(key, None)
    server = sp.Popen([rrwl, "serve", "1280", "720"], env=env)
    app = None
    try:
        for _ in range(100):
            if (Path(directory) / env["WAYLAND_DISPLAY"]).exists():
                break
            time.sleep(0.02)
        app = sp.Popen(["zenity", "--info", "--text=Window check", "--timeout=90"], env=env)
        time.sleep(1)
        cfg = {
            "project": str(root / "tests/fixture"),
            "controller": "Desktop",
            "backend": "rrwl",
            "wait_ready_seconds": 5,
            "socket": str(Path(directory) / "rrwl-check/control.sock"),
        }
        worker(directory, cfg, {"engine": "inspect", "target": "rrwl"})
        if "MAA_ROOT" in os.environ:
            cfg.update(maa=os.environ["MAA_ROOT"], maa_backend="rrwl")
            worker(directory, cfg, {"engine": "inspect", "target": "maa_window"})
            # MaaCore 6.17.5 skips battle subtasks at times=0. This exercises
            # loading the PC guard and restarting the queue on the same handle.
            worker(
                directory,
                dict(cfg, maa_tasks=["Fight", "Custom"], maa_pc_guard=True),
                {
                    "engine": "maa",
                    "tasks": [
                        {"type": "Fight", "params": {"times": 0}},
                        {"type": "Custom", "params": {"task_names": ["AwardCheckSkip"]}},
                    ],
                },
            )
        worker(directory, cfg, {"engine": "maafw", "tasks": [{"name": "Click"}]})
        interrupted_input(directory, cfg)
        if "MAAEND_AGENT_TEST" in os.environ:
            # Keep the original installation untouched. Only the synthetic click
            # runs, with real project resources and custom agent connections.
            src = Path(os.environ["MAAEND_ROOT"]).resolve()
            project = Path(directory) / "probe"
            project.mkdir()
            shutil.copytree(src / "agent", project / "agent")
            for folder in ("resource", "resource_wlroots", "maafw", "data", "locales"):
                (project / folder).symlink_to(src / folder, target_is_directory=True)
            pi = json.loads((src / "interface.json").read_text())
            pi["import"] = []
            pi["task"] = [{"name": "Click", "entry": "Inspect"}]
            pi["resource"][0]["path"].append(str(root / "tests/fixture/resource"))
            (project / "interface.json").write_text(json.dumps(pi))
            cfg.update(project=str(project), controller="Wlroots", trust_agents=True)
            worker(directory, cfg, {"engine": "maafw", "tasks": [{"name": "Click"}]})
    finally:
        for process in (app, server):
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        if "MAA_ROOT" in os.environ:
            worker(
                directory, {"maa": os.environ["MAA_ROOT"]}, {"engine": "inspect", "target": "maa"}
            )
        if "MAAEND_ROOT" in os.environ:
            worker(
                directory,
                {"project": os.environ["MAAEND_ROOT"], "controller": "ADB"},
                {"engine": "inspect"},
            )
        test_windows(directory)
