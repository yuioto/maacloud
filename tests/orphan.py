"""Linux: an abrupt Agent exit must not leave a worker operating the device."""

import json
import os
import select
import shutil
import subprocess as sp
import tempfile
import time
from pathlib import Path

from adb import setup
from network import exe, launch, stop


def test(root):
    sp.run([exe, "provision", root, "test"], check=True)
    local = root / "agent/test"
    local.mkdir()
    cfg = setup(local)
    cfg["wait_ready_seconds"] = 90
    (local / "local.json").write_text(json.dumps(cfg))
    booting = local / "booting"
    booting.touch()
    # Instrument only the temporary fake ADB. Its parent is the isolated native worker.
    with Path(cfg["adb"]).open("a") as script:
        script.write('\nPath(__file__).with_name(str(os.getppid()) + ".pid").touch()\n')

    relay = launch(["serve", root / "relay", "127.0.0.1:0"])
    agent = None
    try:
        url = "http://" + relay.stderr.readline().strip().split()[-1]
        args = ["agent", url, root / "agent/test.secret.json"]

        def call(**req):
            out = sp.check_output(
                [exe, "call", url, root / "client/test.secret.json", json.dumps(req)], timeout=18
            )
            return json.loads(out)["data"]

        # A self-hosted update may replace the executable between two jobs.
        # Use a private copy so the real installation stays untouched.
        installed = root / "maacloud"
        shutil.copy2(exe, installed)
        agent = sp.Popen([installed, *args], stderr=sp.PIPE, text=True)
        assert agent.stderr.readline().startswith("Agent test ready")
        replacement = root / "replacement"
        replacement.touch()
        replacement.replace(installed)
        probe = dict(action="start", engine="inspect", target="adb")
        run = call(**probe)
        until = time.monotonic() + 5
        while not (marker := next(local.glob("*.pid"), None)):
            assert time.monotonic() < until, "worker never checked Android readiness"
            time.sleep(0.05)
        assert call(action="status")["busy"]
        pid = int(marker.stem)
        assert Path(f"/proc/{pid}/cwd").resolve() == local.resolve()
        # A pidfd remains bound to the original process even if its PID is recycled.
        fd = os.pidfd_open(pid)
        try:
            assert not select.select([fd], [], [], 0)[0]
            agent.kill()
            agent.wait(timeout=5)
            if not select.select([fd], [], [], 5)[0]:
                booting.unlink()
                select.select([fd], [], [], 3)
                raise AssertionError("worker survived Agent crash")
        finally:
            booting.unlink(missing_ok=True)
            os.close(fd)

        until = time.monotonic() + 5
        while True:
            agent = launch(args)
            line = agent.stderr.readline()
            if line.startswith("Agent test ready"):
                break
            agent.wait(timeout=2)
            assert time.monotonic() < until, line
            time.sleep(0.1)
        status = call(action="status")
        previous = status["runs"][0]
        assert not status["busy"] and previous["id"] == run["id"]
        assert previous["state"] == "unknown"
        new = call(**probe)
        until = time.monotonic() + 5
        while (latest := call(action="status")["runs"][0])["state"] == "running":
            assert time.monotonic() < until
        assert latest["id"] == new["id"] and latest["state"] == "succeeded"
        print("live binary replacement, worker exit, Agent recovery and signed probe passed")
    finally:
        if agent and agent.poll() is None:
            stop(agent)
        stop(relay)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        test(Path(folder))
