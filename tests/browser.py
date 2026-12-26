"""End-to-end headless Chrome + WebRTC + isolated rrwl test. No game required."""

import json
import os
import socket
import subprocess as sp
import tempfile
import time
from pathlib import Path

from adb import setup
from network import exe, launch, stop
from playwright.sync_api import sync_playwright


def test(root):
    rrwl = Path(os.getenv("RRWL_BIN", "../rrwl/target/release/rrwl")).resolve()
    env = dict(
        os.environ,
        XDG_RUNTIME_DIR=str(root),
        RRWL_INSTANCE="browser",
        WAYLAND_DISPLAY="wayland-rrwl-browser",
        RRWL_LAYOUT="fullscreen",
        GDK_BACKEND="wayland",
        GSK_RENDERER="cairo",
    )
    for k in ("DISPLAY", "WAYLAND_SOCKET", "RRWL_SOCKET", "RRWL_9P_SOCKET"):
        env.pop(k, None)
    sp.run([exe, "provision", root, "home"], check=True)
    sp.run([exe, "provision", root, "phone"], check=True)
    phone = root / "agent/phone"
    phone.mkdir()
    local = setup(phone)
    local.update(video="adb", allow_control=True)
    # Test form and scheduling without dispatching a real game task.
    local.update(maa=str(phone), maa_tasks=["Fight", "Award", "StartUp", "Mall", "Infrast"])
    (phone / "local.json").write_text(json.dumps(local))
    config = root / "agent/home/local.json"
    config.parent.mkdir()
    config.write_text(
        json.dumps(
            dict(
                video="rrwl",
                allow_control=True,
                project=str(Path("tests/fixture").resolve()),
                backend="rrwl",
                controller="Desktop",
                socket=str(root / "rrwl-browser/control.sock"),
            )
        )
    )
    procs = []
    try:
        procs.append(sp.Popen([rrwl, "serve", "1280", "720"], env=env, stderr=sp.PIPE, text=True))
        time.sleep(0.3)
        procs.append(
            sp.Popen(
                ["zenity", "--info", "--text=MaaCloud smoke"], env=env, stderr=sp.PIPE, text=True
            )
        )
        relay = launch(["serve", root / "relay", "127.0.0.1:0"])
        procs.append(relay)
        url = "http://" + relay.stderr.readline().strip().split()[-1]
        procs.append(launch(["agent", url, root / "agent/home.secret.json"]))
        procs.append(launch(["agent", url, root / "agent/phone.secret.json"]))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        ui = launch(["ui", url, root / "client", str(port)])
        procs.append(ui)
        address = ui.stderr.readline().strip().split()[-1]
        with sync_playwright() as pw:
            chrome = pw.chromium.launch(
                executable_path=os.getenv("CHROME", "/usr/bin/google-chrome-stable"),
                headless=True,
                args=["--disable-background-networking"],
            )
            page = chrome.new_page(viewport={"width": 1280, "height": 900})
            page.on("pageerror", lambda err: print("page error:", err))
            page.set_default_timeout(20000)

            def wait(expr):
                for _ in range(200):
                    if page.evaluate(expr):
                        return
                    page.wait_for_timeout(100)
                raise RuntimeError(page.locator("main").inner_text()[:500])

            page.goto(address)
            page.wait_for_selector("#online.ok")
            page.select_option("#engine", "maafw")
            page.wait_for_selector("#choices select")
            page.click("#start")
            page.wait_for_selector('#runs .row:has-text("Completed")')
            assert "maafw · Click" in page.locator("#runs").inner_text()
            page.click('#runs button:text("Log")')
            wait("document.querySelector('#log').textContent.includes('completed Inspect')")
            page.click("#hide")
            # A waiting schedule must not slip between stop and takeover.
            page.select_option("#engine", "mock")
            page.fill("#params", '{"seconds":90}')
            page.click("#start")
            page.wait_for_selector('#runs .row:has-text("Running")')
            page.evaluate("""call({action:'schedule',first:Math.floor(Date.now()/1000)+2,
                job:{action:'start',engine:'mock',seconds:0.1}})""")
            page.wait_for_timeout(2200)
            page.once("dialog", lambda dialog: dialog.accept())
            page.click("#control")
            wait("document.querySelector('#video').videoWidth > 0")
            wait("channel?.readyState === 'open'")
            status = page.evaluate("call({action:'status'})")
            assert status["runs"][0]["state"] == "cancelled"
            assert status["busy"] and status["plans"][0]["remaining"] == 1
            assert status["session_id"] == page.evaluate("session")
            page.wait_for_selector('#runs .row:has-text("Stopped")')
            assert page.is_disabled("#start")
            page.locator("#video").click(position={"x": 12, "y": 12})

            def send_key(state):
                return sp.run(
                    [rrwl, "write", "/windows/1/input", "key 30 " + state], env=env, stderr=sp.PIPE
                ).returncode

            page.keyboard.down("a")
            page.wait_for_timeout(400)
            assert send_key("down") != 0, "remote key was not held"
            print("video", page.eval_on_selector("#video", "v=>[v.videoWidth,v.videoHeight]"))
            page.click("#disconnect")
            page.wait_for_selector("#view:enabled")
            page.wait_for_timeout(900)
            assert send_key("down") == send_key("up") == 0, "key stuck"
            status = page.evaluate("call({action:'status'})")
            assert status["session_id"] is None
            assert status["plans"][0]["last"] == status["runs"][0]["id"]
            assert status["runs"][0]["state"] == "succeeded"
            print("atomic handover and deferred schedule passed")
            page.keyboard.up("a")
            if os.getenv("MAACLOUD_MEDIA_EXPIRY") == "1":
                # Use the real five-minute grant. A browser that never sends
                # disconnect must still relinquish input and unblock the node.
                page.click("#control")
                wait("channel?.readyState === 'open' && screenVideo.videoWidth === 1280")
                page.locator("#video").focus()
                page.keyboard.down("a")
                page.wait_for_timeout(400)
                assert send_key("down") != 0
                started = time.monotonic()
                decoded = 0
                print("waiting for the signed five-minute grant to expire", flush=True)
                while time.monotonic() - started < 280:
                    page.wait_for_timeout(20000)
                    frames = page.evaluate("screenVideo.getVideoPlaybackQuality().totalVideoFrames")
                    assert frames > decoded, "video stalled before grant expiry"
                    decoded = frames
                    assert page.evaluate("channel?.readyState === 'open'")
                    print("frames", decoded, flush=True)
                page.wait_for_timeout(15000)
                while send_key("down") != 0:
                    assert time.monotonic() - started < 305, "expiry left a pressed key"
                    page.wait_for_timeout(250)
                released = time.monotonic() - started
                assert send_key("up") == 0
                assert 290 <= released < 305, released
                wait("call({action:'status'}).then(s=>!s.busy && s.session_id===null)")
                print("node released input after", round(released, 1), "seconds", flush=True)
                page.wait_for_selector("#view:enabled", timeout=30000)
                elapsed = time.monotonic() - started
                assert 290 <= elapsed < 340, elapsed
                wait("!peer && !manual && !channel")
                page.keyboard.up("a")
                print("browser disconnected after", round(elapsed, 1), "seconds", flush=True)
            # A cancelled offer can arrive after a different node has connected.
            # Hold only the reply. The original agent already owns the seat.
            page.evaluate("""() => {
                const fetch = window.fetch;
                window.fetch = async (url, options) => {
                    const answer = await fetch(url,options);
                    if (url==='/node/home' && JSON.parse(options.body).action==='offer') {
                        window.fetch=fetch;
                        await new Promise(resolve => {window.resumeAnswer=resolve;});
                    }
                    return answer;
                };
            }""")
            page.click("#control")
            wait("!!window.resumeAnswer")
            assert page.evaluate("call({action:'status'})")["busy"]
            page.click("#disconnect")
            page.select_option("#nodes", "phone")
            wait("capabilities?.controller === 'ADB'")
            page.click("#view")
            wait("peer?.connectionState === 'connected' && screenVideo.videoWidth === 1280")
            page.evaluate("window.resumeAnswer()")
            for _ in range(20):
                home = page.evaluate("post('/node/home',{action:'status'})")
                if home["ok"] and not home["data"]["busy"]:
                    break
                page.wait_for_timeout(100)
            assert page.evaluate("peer?.connectionState === 'connected'"), (
                "late offer closed new peer"
            )
            assert home["ok"] and not home["data"]["busy"], "cancelled offer kept the old seat"
            # A second authorized client can end the session while ICE still
            # looks connected. An authenticated refresh should clear the UI.
            page.evaluate("call({action:'disconnect',id:session})")
            page.evaluate("refresh()")
            page.wait_for_selector("#view:enabled", timeout=4000)
            assert page.evaluate("!peer && !session && !channel")
            print("cancelled offer across nodes passed")
            assert "Completed" not in page.locator("#runs").inner_text()
            page.select_option("#engine", "maa")
            assert page.locator("#choices option").count() == 6
            page.select_option("#choices > select", label="CN daily routine")
            default = json.loads(page.input_value("#params"))["tasks"]
            assert [t["type"] for t in default] == ["StartUp", "Mall", "Award"]
            assert not default[1]["params"]["shopping"] and not default[1]["params"]["credit_fight"]
            assert not default[2]["params"]["recruit"]
            for label in ["Auto-deploy 1-7 once", "Run Annihilation once", "Rotate base staff"]:
                page.get_by_label(label).check()
            combined = json.loads(page.input_value("#params"))["tasks"]
            assert [t["type"] for t in combined] == [
                "StartUp",
                "Fight",
                "Fight",
                "Mall",
                "Infrast",
                "Award",
            ]
            for task, stage in zip(combined[1:3], ("1-7", "Annihilation"), strict=True):
                p = task["params"]
                assert p["stage"] == stage and p["times"] == p["series"] == 1
                assert p["medicine"] == p["stone"] == p["medicine_expire_days"] == 0
            assert (
                combined[4]["params"]["mode"] == 0 and combined[4]["params"]["drones"] == "_NotUse"
            )
            page.select_option("#choices > select", "Fight")
            print("classic daily defaults and opt-in battles passed")
            page.get_by_label("Stage").fill("CE-5")
            page.get_by_label("Runs", exact=True).fill("2")
            fight = json.loads(page.input_value("#params"))["tasks"][0]
            assert fight["params"] == {
                "stage": "CE-5",
                "times": 2,
                "medicine": 0,
                "stone": 0,
                "medicine_expire_days": 0,
                "series": 1,
            }
            page.fill("#timeout", "120")
            page.fill("#recipeName", "日常测试")
            page.click("#saveRecipe")
            page.wait_for_selector("#recipes")
            page.select_option("#choices > select", "Award")
            page.click("#appendRecipe")
            wait("JSON.parse(document.querySelector('#params').value).tasks.length===2")
            steps = json.loads(page.input_value("#params"))["tasks"]
            assert [item["type"] for item in steps] == ["Award", "Fight"]
            page.fill("#timeout", "60")
            page.click("#loadRecipe")
            wait("document.querySelector('#timeout').value==='120'")
            assert json.loads(page.input_value("#params")) == {"tasks": [fight]}
            assert not page.locator("#runs .row").count()
            page.click("#timing summary")
            page.click("#daily")
            page.fill("#first", time.strftime("%Y-%m-%dT%H:%M", time.localtime(time.time() + 1800)))
            page.click("#schedule")
            page.wait_for_selector("#plans .row")
            assert "maa · Fight" in page.locator("#plans").inner_text()
            assert "30 left" in page.locator("#plans").inner_text()
            page.once("dialog", lambda dialog: dialog.accept())
            page.click("#deleteRecipe")
            page.wait_for_selector("#recipeList", state="hidden")
            assert "maa · Fight" in page.locator("#plans").inner_text()
            print("save, append, reload and delete recipe passed")
            page.click('#plans button:text("Pause")')
            page.wait_for_selector('#plans button:text("Resume")')
            page.click('#plans button:text("Resume")')
            page.wait_for_selector('#plans button:text("Pause")')
            page.once("dialog", lambda dialog: dialog.accept())
            page.click('#plans button:text("Skip once")')
            page.wait_for_selector('#plans .row:has-text("29 left")')
            page.click('#plans button:text("Remove")')
            page.wait_for_selector("#plansBox", state="hidden")
            print("classic form and schedule passed")
            page.select_option("#engine", "maafw")
            page.fill("#choices input:not([type=checkbox])", "42")
            flags = page.locator("#choices fieldset input")
            flags.nth(0).click()
            assert not flags.nth(0).evaluate("el=>el.validity.valid")
            flags.nth(1).click()
            flags.nth(0).click()
            assert flags.nth(2).is_disabled()
            page.get_by_role("switch").click()
            opts = json.loads(page.input_value("#params"))["tasks"][0]["option"]
            assert opts["Check"] == "Yes" and opts["Flags"] == ["B", "A"]
            page.click("#start")
            page.wait_for_selector('#runs .row:has-text("Completed")')
            commands = phone / "commands"
            assert "shell input tap 42 15" in commands.read_text()
            # A task can finish between the last refresh and the user's click.
            # A stale stop confirmation would be dismissed by the headless browser.
            page.evaluate("""() => {
                current={id:'already-finished'};
                document.querySelector('#control').click();
            }""")
            wait("document.querySelector('#video').videoWidth === 1280")
            wait("channel?.readyState === 'open'")
            page.locator("#video").click()
            for _ in range(50):
                if commands.read_text().count("shell input tap") >= 2:
                    break
                page.wait_for_timeout(100)
            assert commands.read_text().count("shell input tap") == 2
            page.click("#disconnect")
            page.wait_for_selector("#view:enabled")
            print("ADB form and manual control passed")
            page.set_viewport_size({"width": 390, "height": 844})
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
            print("browser smoke passed")
            chrome.close()
    finally:
        for p in reversed(procs):
            stop(p)
        for f in config.parent.glob("*.log"):
            print(f.read_text(errors="replace")[-550:])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        test(Path(d))
