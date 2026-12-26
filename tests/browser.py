"""End-to-end headless Chrome + WebRTC + isolated rrwl test. No game required."""
import json
import os
from pathlib import Path
import socket
import sys
import subprocess as sp
import tempfile
import time
from playwright.sync_api import sync_playwright
from network import exe, launch, stop


def test(root):
    rrwl = Path(os.getenv("RRWL_BIN", "../rrwl/target/release/rrwl")).resolve()
    env = dict(os.environ, XDG_RUNTIME_DIR=str(root), RRWL_INSTANCE="browser",
               WAYLAND_DISPLAY="wayland-rrwl-browser", RRWL_LAYOUT="fullscreen",
               GDK_BACKEND="wayland", GSK_RENDERER="cairo")
    for k in ("DISPLAY","WAYLAND_SOCKET","RRWL_SOCKET","RRWL_9P_SOCKET"):
        env.pop(k, None)
    sp.run([exe, "provision", root, "home"], check=True)
    config = root / "agent/home/local.json"
    config.parent.mkdir()
    config.write_text(json.dumps(dict(python=sys.executable,video="rrwl",allow_control=True,
        project=str(Path("tests/fixture").resolve()),backend="rrwl",controller="Desktop",
        socket=str(root / "rrwl-browser/control.sock"))))
    procs = []
    try:
        procs.append(sp.Popen([rrwl, "serve", "1280", "720"], env=env,stderr=sp.PIPE,text=True))
        time.sleep(.3)
        procs.append(sp.Popen(["zenity","--info","--text=MaaCloud smoke"],env=env,stderr=sp.PIPE,text=True))
        relay=launch(["serve",root/"relay","127.0.0.1:0"])
        procs.append(relay)
        url="http://"+relay.stderr.readline().strip().split()[-1]
        procs.append(launch(["agent",url,root/"agent/home.secret.json"]))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1",0))
            port=sock.getsockname()[1]
        ui=launch(["ui",url,root/"client",str(port)])
        procs.append(ui)
        address=ui.stderr.readline().strip().split()[-1]
        with sync_playwright() as pw:
            chrome=pw.chromium.launch(executable_path=os.getenv("CHROME","/usr/bin/google-chrome-stable"),
                headless=True,args=["--disable-background-networking","--disable-features=WebRtcHideLocalIpsWithMdns"])
            page=chrome.new_page(viewport={"width":1280,"height":900})
            page.on("pageerror",lambda err:print("page error:",err))
            page.set_default_timeout(20000)
            def wait(expr):
                for _ in range(200):
                    if page.evaluate(expr):
                        return
                    page.wait_for_timeout(100)
                raise RuntimeError(page.locator("main").inner_text()[:500])
            page.goto(address)
            page.wait_for_selector("#online.ok")
            page.select_option("#engine","maafw")
            page.wait_for_selector("#choices select")
            page.click("#start")
            page.wait_for_selector('#runs .row:has-text("Completed")')
            page.click('#runs button:text("Log")')
            wait("document.querySelector('#log').textContent.includes('completed Inspect')")
            page.click("#hide")
            page.click("#control")
            wait("document.querySelector('#video').videoWidth > 0")
            wait("channel?.readyState === 'open'")
            page.locator("#video").click(position={"x":12,"y":12})
            page.keyboard.press("a")
            page.screenshot(path="/tmp/maacloud-browser.png",full_page=True)
            print("video",page.eval_on_selector("#video","v=>[v.videoWidth,v.videoHeight]"))
            page.click("#disconnect")
            page.wait_for_selector("#view:enabled")
            print("browser smoke passed")
            chrome.close()
    finally:
        for p in reversed(procs):
            stop(p)
        for f in config.parent.glob("*.log"):
            print(f.read_text(errors="replace")[-550:])


if __name__=="__main__":
    with tempfile.TemporaryDirectory() as d:
        test(Path(d))
