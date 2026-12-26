"""Signed window jobs and browser takeover inside a temporary rrwl + XWayland."""

import json
import os
import socket
import subprocess as sp
import tempfile
import time
from pathlib import Path

from network import exe
from playwright.sync_api import sync_playwright
from x11 import ROOT, drain, isolated_display, running, window
from Xlib import X


def test(root, connection):
    title = "Window fixture"
    target = window(connection, 30, title, 0x148492)
    target.configure(width=960, height=600)
    window(connection, 1010, "Unaffected", 0xFF1122)
    connection.sync()
    drain(connection)
    cfg = dict(
        x11=dict(title=title, input=True),
        video="x11",
        allow_control=True,
        backend="x11",
        project=str(ROOT / "tests/fixture"),
        controller="Desktop",
        wait_ready_seconds=4,
    )
    if maa := os.environ.get("MAA_ROOT"):
        cfg.update(maa=maa, maa_backend="x11", maa_tasks=["StartUp", "Custom"])
    sp.run([exe, "provision", root, "local"], check=True)
    node = root / "agent/local"
    node.mkdir()
    marker = root / "should-not-start"
    cfg["game_profile"] = "game.json"
    (node / "game.json").write_text(
        json.dumps({"program": "/usr/bin/touch", "args": [str(marker)]})
    )
    (node / "local.json").write_text(json.dumps(cfg))
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        args = [exe, "standalone", root, str(sock.getsockname()[1])]
    with running(*args, stderr=sp.PIPE, text=True) as process, sync_playwright() as pw:
        url = next(line for line in process.stderr if line.startswith("Open ")).split()[-1]
        chrome = pw.chromium.launch(
            executable_path=os.getenv("CHROME", "/usr/bin/google-chrome-stable"),
            headless=True,
            args=["--disable-background-networking"],
        )
        page = chrome.new_page()
        page.set_default_timeout(20000)

        def wait(expression):
            for _ in range(180):
                if page.evaluate(expression):
                    return
                page.wait_for_timeout(100)
            raise TimeoutError(expression + " " + page.locator("#alert").inner_text())

        def job(**request):
            cmd = {"action": "start", "timeout": 25, **request}
            run = page.evaluate("req=>call(req)", cmd)
            for _ in range(80):
                status = page.evaluate("call({action:'status'})")
                latest = status["runs"][0]
                assert latest["id"] == run["id"]
                if latest["state"] != "running":
                    break
                time.sleep(0.2)
            log = page.evaluate("id=>call({action:'log',id})", run["id"])["log"]
            assert latest["state"] == "succeeded", log
            print(latest["label"], "passed")
            return log

        page.goto(url)
        wait("capabilities?.control && capabilities.video==='x11'")
        if maa:
            page.select_option("#engine", "inspect")
            page.select_option("#choices select", "maa_window")
            assert "MaaCore window ready" in job(engine="inspect", target="maa_window")
            page.select_option("#engine", "maa")
            assert "UI scale to 100%" in page.inner_text("#choices")
            assert "reuse an existing game window" in page.inner_text("#choices")
            assert not json.loads(page.input_value("#params"))["tasks"][0]["params"][
                "start_game_enabled"
            ]
            job(
                engine="maa",
                tasks=[{"type": "Custom", "params": {"task_names": ["AwardCheckSkip"]}}],
            )
            assert not drain(connection)
        job(engine="maafw", tasks=[{"name": "Click"}])
        events = [e for e in drain(connection) if e.type in (X.ButtonPress, X.ButtonRelease)]
        assert [e.type for e in events] == [X.ButtonPress, X.ButtonRelease]
        assert all(e.window.id == target.id for e in events)
        page.click("#control")
        wait(
            "screenVideo.videoWidth===960 && screenVideo.videoHeight===600 && channel?.readyState==='open'"
        )
        page.locator("#video").click()
        page.keyboard.down("a")
        page.wait_for_timeout(400)
        page.click("#disconnect")
        page.wait_for_selector("#view:enabled")
        wait("!current && !manual && !peer")
        events = drain(connection)
        assert all(e.window.id == target.id for e in events)
        clicks = [e for e in events if e.type == X.ButtonPress]
        assert len(clicks) == 1
        assert abs(clicks[0].event_x - 480) <= 3 and abs(clicks[0].event_y - 300) <= 3
        assert [e.type for e in events if e.detail == 38] == [X.KeyPress, X.KeyRelease]
        print("browser click, keyboard release and window isolation passed")
        chrome.close()
    assert not marker.exists()
    assert target.get_geometry().width == 960
    print("external window reused and left untouched on node shutdown")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder, isolated_display() as display:
        test(Path(folder), display)
