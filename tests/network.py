"""End-to-end smoke test with an isolated relay and fresh keys."""

import json
import os
import sqlite3
import subprocess as sp
import tempfile
import time
from pathlib import Path

from adb import setup

exe = Path(os.getenv("MAACLOUD", "target/debug/maacloud")).resolve()


def launch(args):
    return sp.Popen([exe, *args], stderr=sp.PIPE, text=True)


def stop(p):
    p.terminate()
    p.wait(timeout=5)
    print(p.stderr.read()[-500:])


def test(root):
    sp.run([exe, "provision", root, "test"], check=True)
    local = root / "agent/test"
    local.mkdir()
    cfg = setup(local)
    cfg["controller"] = "My phone"
    pi_file = local / "interface.json"
    pi = json.loads(pi_file.read_text())
    pi["controller"][0]["name"] = cfg["controller"]
    pi["option"]["Private"] = {
        "type": "input",
        "inputs": [{"name": "pwd", "password": True, "default": "HIDDEN-DEFAULT"}],
    }
    pi["task"].append({"name": "Login", "entry": "Inspect", "option": ["Private"]})
    pi_file.write_text(json.dumps(pi))
    (local / "local.json").write_text(json.dumps(cfg))
    profile = "test.secret.json"
    relay = launch(["serve", root / "relay", "127.0.0.1:0"])
    agent = None
    try:
        url = "http://" + relay.stderr.readline().strip().split()[-1]
        agent = launch(["agent", url, root / "agent" / profile])
        assert "ready" in agent.stderr.readline()
        duplicate = sp.run(
            [exe, "agent", url, root / "agent" / profile], capture_output=True, timeout=5
        )
        assert duplicate.returncode != 0 and b"already running" in duplicate.stderr

        def call(**req):
            out = sp.check_output(
                [exe, "call", url, root / "client" / profile, json.dumps(req)], timeout=18
            )
            return json.loads(out)["data"]

        assert not call(action="status")["busy"]
        catalog = call(action="catalog")
        assert catalog["adb"] and catalog["options"]["Private"]["locked"]
        assert "HIDDEN-DEFAULT" not in json.dumps(catalog)
        task = {"name": "Login", "option": {"Private": {"pwd": "PRIVATE-MARKER"}}}
        request = {
            "action": "template_save",
            "name": "login",
            "job": {"action": "start", "engine": "maafw", "tasks": [task]},
        }
        result = sp.run(
            [exe, "call", url, root / "client" / profile, "-"],
            input=json.dumps(request),
            capture_output=True,
            text=True,
            timeout=18,
        )
        assert result.returncode and "password" in json.loads(result.stdout)["error"]
        assert not call(action="templates")
        assert not (local / "commands").exists()
        run = call(action="start", engine="mock", seconds=0.1, note="PRIVATE-MARKER")
        time.sleep(0.4)
        assert call(action="status")["runs"][0]["state"] == "succeeded"
        assert "finished" in call(action="log", id=run["id"])["log"]
        second = call(action="start", engine="mock", seconds=20)
        assert call(action="stop", id=second["id"])["idle"]
        assert call(action="status")["runs"][0]["state"] == "cancelled"
        # The ADB transport is online but Android is not ready. Confirm the
        # supervisor stops a real worker and never injects input in this phase.
        (local / "booting").touch()
        probe = call(action="start", engine="inspect", target="adb", timeout=1)
        time.sleep(1.6)
        latest = call(action="status")["runs"][0]
        assert latest["id"] == probe["id"] and latest["state"] == "timed_out"
        assert "waiting for adb" in call(action="log", id=probe["id"])["log"]
        (local / "booting").unlink()
        call(action="start", engine="inspect", target="adb")
        time.sleep(0.4)
        assert call(action="status")["runs"][0]["state"] == "succeeded"
        assert set((local / "commands").read_text().splitlines()) == {
            "-s fixture shell getprop sys.boot_completed"
        }
        print("signed device checks and real worker timeout passed")
        with sqlite3.connect(root / "relay" / "relay.sqlite") as db:
            assert db.execute("PRAGMA journal_mode").fetchone() == ("wal",)
            for cmd, reply in db.execute("SELECT command,reply FROM packets"):
                assert b"PRIVATE-MARKER" not in cmd and b"finished" not in reply
        plan = call(
            action="schedule",
            first=int(time.time()) + 3,
            job={"action": "start", "engine": "mock", "seconds": 0.1},
        )
        stop(relay)
        # Read local results before restarting the relay. A queued network
        # dispatch cannot satisfy this assertion.
        until = time.monotonic() + 18
        with sqlite3.connect(root / "agent/test/jobs.sqlite") as jobs:
            while time.monotonic() < until:
                row = jobs.execute(
                    "SELECT runs.id,runs.state FROM schedules JOIN runs ON runs.id=schedules.last "
                    "WHERE schedules.id=? AND remaining=0",
                    (plan["id"],),
                ).fetchone()
                if row and row[1] == "succeeded":
                    break
                time.sleep(0.15)
            else:
                raise AssertionError("offline schedule did not finish")
        addr = url.removeprefix("http://")
        relay = launch(["serve", root / "relay", addr])
        assert addr in relay.stderr.readline()
        status = call(action="status")
        assert status["plans"][0]["last"] == status["runs"][0]["id"] == row[0]
        assert len(status["runs"]) == 5
        print("exclusive agent, offline execution and relay restart passed")
        print("network smoke passed")
    finally:
        if agent:
            stop(agent)
        stop(relay)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        test(Path(d))
