"""Optional local engine integration, uses an isolated test window only."""

import json
import os
import shutil
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

root = Path(__file__).resolve().parents[1]
script = "\n".join(
    (root / f"workers/{name}.py").read_text()
    for name in ("classic", "pi", "display", "framework", "run")
)


def worker(cwd, cfg, job):
    sp.run(
        [sys.executable, "-I", "-u", "-c", script],
        cwd=cwd,
        input=json.dumps({"local": cfg, "job": job}).encode(),
        timeout=45,
        check=True,
    )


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
            "socket": str(Path(directory) / "rrwl-check/control.sock"),
        }
        worker(directory, cfg, {"engine": "maafw", "tasks": [{"name": "Click"}]})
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
