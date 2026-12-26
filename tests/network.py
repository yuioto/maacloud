"""End-to-end smoke test with an isolated relay and fresh keys."""

import json
import os
import sqlite3
import subprocess as sp
import tempfile
import time
from pathlib import Path

exe = Path(os.getenv("MAACLOUD", "target/debug/maacloud")).resolve()


def launch(args):
    return sp.Popen([exe, *args], stderr=sp.PIPE, text=True)


def stop(p):
    p.terminate()
    p.wait(timeout=5)
    print(p.stderr.read()[-500:])


def test(root):
    sp.run([exe, "provision", root, "test"], check=True)
    profile = "test.secret.json"
    relay = launch(["serve", root / "relay", "127.0.0.1:0"])
    agent = None
    try:
        url = "http://" + relay.stderr.readline().strip().split()[-1]
        agent = launch(["agent", url, root / "agent" / profile])
        assert "ready" in agent.stderr.readline()

        def call(**req):
            out = sp.check_output(
                [exe, "call", url, root / "client" / profile, json.dumps(req)], timeout=10
            )
            return json.loads(out)["data"]

        assert not call(action="status")["busy"]
        run = call(action="start", engine="mock", seconds=0.1, note="PRIVATE-MARKER")
        time.sleep(0.4)
        assert call(action="status")["runs"][0]["state"] == "succeeded"
        assert "finished" in call(action="log", id=run["id"])["log"]
        second = call(action="start", engine="mock", seconds=20)
        assert call(action="stop", id=second["id"])["idle"]
        assert call(action="status")["runs"][0]["state"] == "cancelled"
        with sqlite3.connect(root / "relay" / "relay.sqlite") as db:
            assert db.execute("PRAGMA journal_mode").fetchone() == ("wal",)
            for cmd, reply in db.execute("SELECT command,reply FROM packets"):
                assert b"PRIVATE-MARKER" not in cmd and b"finished" not in reply
        print("network smoke passed")
    finally:
        if agent:
            stop(agent)
        stop(relay)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        test(Path(d))
