"""Both real engines, one fake phone, one schedule time, no relay at dispatch."""

import json
import os
import sqlite3
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

from adb import setup
from network import exe, launch, stop


def test(root):
    sp.run([exe, "provision", root, "night"], check=True)
    local = root / "agent/night"
    local.mkdir()
    cfg = setup(local)
    cfg.update(python=sys.executable, maa=os.environ["MAA_ROOT"], maa_tasks=["Custom"])
    (local / "local.json").write_text(json.dumps(cfg))
    profile = "night.secret.json"
    relay = launch(["serve", root / "relay", "127.0.0.1:0"])
    agent = None
    try:
        url = "http://" + relay.stderr.readline().split()[-1]
        args = ["agent", url, root / "agent" / profile]
        agent = launch(args)
        assert "ready" in agent.stderr.readline()
        first = int(time.time()) + 7
        tasks = {
            "maa": {"type": "Custom", "params": {"task_names": ["AwardCheckSkip"]}},
            "maafw": {"name": "Click"},
        }
        plans = {}
        for engine, task in tasks.items():
            job = dict(action="start", engine=engine, tasks=[task], timeout=30)
            request = dict(action="schedule", first=first, grace=90, job=job)
            result = sp.check_output(
                [exe, "call", url, root / "client" / profile, "-"],
                input=json.dumps(request).encode(),
                timeout=15,
            )
            plans[json.loads(result)["data"]["id"]] = engine
        stop(relay)
        stop(agent)
        assert time.time() < first and not (local / "commands").exists()
        agent = launch(args)
        assert "ready" in agent.stderr.readline()
        assert relay.poll() is not None

        until = time.monotonic() + 80
        with sqlite3.connect(local / "jobs.sqlite") as db:
            while time.monotonic() < until:
                rows = db.execute(
                    "SELECT schedules.id,runs.engine,runs.state,runs.started,runs.ended,runs.id "
                    "FROM schedules JOIN runs ON runs.id=schedules.last "
                    "WHERE remaining=0 ORDER BY runs.rowid"
                ).fetchall()
                if len(rows) == 2 and all(row[4] is not None for row in rows):
                    break
                assert agent.poll() is None
                time.sleep(0.2)
            assert len(rows) == db.execute("SELECT count(*) FROM runs").fetchone()[0] == 2
        assert {row[0]: row[1] for row in rows} == plans
        for _, engine, state, _, _, run_id in rows:
            log = (local / f"{run_id}.log").read_text(errors="replace")
            assert state == "succeeded", log[-1200:]
            assert ("MaaCore event 3" if engine == "maa" else "completed Inspect") in log
        assert first <= rows[0][3] <= rows[0][4] <= rows[1][3] <= rows[1][4]
        assert (local / "commands").read_text().count("shell input tap") == 1
        print("offline restart, simultaneous schedules and both native engines passed")
    finally:
        for process in (agent, relay):
            if process and process.poll() is None:
                stop(process)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        test(Path(directory))
