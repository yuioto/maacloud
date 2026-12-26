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
exe = Path(os.getenv("MAACLOUD", root / "target/debug/maacloud")).resolve()


def worker(cwd, cfg, job, *, expect_error=None):
    request = dict(local=cfg, job=dict(action="start", **job), id="test")
    result = sp.run(
        [exe, "__worker", str(os.getpid())],
        cwd=cwd,
        process_group=0,
        input=json.dumps(request).encode(),
        stdout=sp.PIPE,
        stderr=sp.STDOUT,
        timeout=60,
    )
    text = result.stdout.decode(errors="replace")
    if expect_error:
        assert result.returncode != 0 and expect_error in text, text[-1200:]
    else:
        assert result.returncode == 0, f"engine exited {result.returncode} {text[-1200:]}"
    return text


def interrupted_input(directory, cfg):
    # Occupy the seat outside the node and crash without releasing held input.
    # Two separate calls must not share an input lease. A probe may still view.
    hold = """
import json, os, signal, socket, sys
def send(request):
    s = socket.socket(socket.AF_UNIX)
    s.connect(sys.argv[1])
    s.sendall(json.dumps(request).encode() + b"\\n")
    assert s.recv(5) == bytes(5)
    return s
lease = send(dict(op="guard", window=1))
for event in ("motion 15 15", "button 272 down", "key 42 down"):
    send(dict(op="write", path="/windows/1/input",data=event)).close()
print("ready", flush=True)
signal.pause()
"""
    child = sp.Popen(
        [sys.executable, "-I", "-c", hold, cfg["socket"]], cwd=directory, stdout=sp.PIPE
    )
    task = {"engine": "maafw", "tasks": [{"name": "Click"}]}
    try:
        assert child.stdout.readline().strip() == b"ready"
        worker(directory, cfg, {"engine": "inspect", "target": "rrwl"})
        worker(directory, cfg, task, expect_error="window input is busy")
    finally:
        child.kill()
        child.wait(timeout=4)
    assert child.returncode == -signal.SIGKILL
    worker(directory, cfg, task)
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
            cfg.update(
                project=str(project),
                controller="Wlroots",
                framework_dir=str(src / "maafw"),
                trust_agents=True,
            )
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
                {"engine": "inspect", "target": "maafw"},
            )
        test_windows(directory)
