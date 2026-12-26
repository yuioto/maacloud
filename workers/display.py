"""Local capture and input. Paths and window IDs are fixed by the operator."""

import json
import os
import select
import socket
import struct
import subprocess
import time
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from workers.x11 import X11Window


def wait_ready(cfg, kind, *, probe=False):
    """Only wait before a task starts. Never replay a task after a failed action."""
    seconds = cfg.get("wait_ready_seconds", 0)
    if type(seconds) is not int or not 0 <= seconds <= 600:
        raise ValueError("wait_ready_seconds must be 0–600")
    if not seconds and not probe:
        return
    deadline = time.monotonic() + (seconds or 5)
    print("waiting for", kind)
    while True:
        ready = False
        try:
            if kind == "adb":
                # ADB can report 'device' while Android is still booting.
                state = subprocess.run(
                    [
                        cfg.get("adb", "adb"),
                        "-s",
                        cfg["serial"],
                        "shell",
                        "getprop",
                        "sys.boot_completed",
                    ],
                    stdin=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    timeout=max(0.01, min(4, deadline - time.monotonic())),
                )
                ready = state.returncode == 0 and state.stdout.strip() == b"1"
            elif kind == "rrwl":
                ready = Display(cfg).mapped()
            elif kind == "x11":
                X11Window(cfg).close()
                ready = True
            else:
                raise ValueError("unknown readiness target")
        except (OSError, subprocess.TimeoutExpired, RuntimeError):
            pass
        if ready:
            print(kind, "ready")
            return
        left = deadline - time.monotonic()
        if left <= 0:
            raise RuntimeError(kind + " not ready, check the local device binding")
        time.sleep(min(1, left))


class Display:
    backend = "rrwl"

    def __init__(self, cfg):
        self.window = int(cfg.get("window", 1))
        self.socket = cfg.get("socket") or os.getenv("RRWL_SOCKET")
        if not self.socket:
            name = "rrwl"
            if os.getenv("RRWL_INSTANCE"):
                name += "-" + os.environ["RRWL_INSTANCE"]
            self.socket = str(Path(os.environ["XDG_RUNTIME_DIR"]) / name / "control.sock")
        self.held = set()
        self.guard = None

    def exchange(self, sock, req):
        sock.settimeout(5)
        sock.connect(self.socket)
        sock.sendall(json.dumps(req).encode() + b"\n")
        with sock.makefile("rb") as stream:
            header = stream.read(5)
            if len(header) != 5:
                raise RuntimeError("rrwl closed the connection")
            status, n = struct.unpack(">BI", header)
            if n > 4096 * 4096 * 4:
                raise ValueError("oversized response")
            payload = stream.read(n)
            if status and req["op"] == "guard" and payload == b"window already guarded":
                raise RuntimeError("rrwl window input is busy. End other control sessions first")
            if len(payload) != n or status:
                raise RuntimeError("rrwl request failed")
            return payload

    def guard_input(self):
        if self.guard is not None:
            if select.select([self.guard], [], [], 0)[0]:
                raise RuntimeError("rrwl input guard disconnected")
            return
        sock = socket.socket(socket.AF_UNIX)
        try:
            self.exchange(sock, {"op": "guard", "window": self.window})
        except BaseException:
            sock.close()
            raise
        self.guard = sock

    def request(self, file, data=None):
        req = {"op": "read", "path": f"/windows/{self.window}/{file}"}
        if data is not None:
            if file == "input":
                self.guard_input()
            req.update(op="write", data=data)
        with socket.socket(socket.AF_UNIX) as sock:
            return self.exchange(sock, req)

    def mapped(self):
        return json.loads(self.request("info"))["mapped"] is True

    def scroll(self, dx, dy):
        self.request("input", f"scroll {int(dx)} {int(dy)}")
        return True

    def capture(self):
        import numpy as np

        info = json.loads(self.request("info"))
        data = self.request("frame.rgba")
        return np.frombuffer(data, dtype=np.uint8).reshape(info["height"], info["width"], 4)

    def motion(self, x, y):
        self.request("input", f"motion {int(x)} {int(y)}")
        return True

    def press(self, kind, code, down):
        key = kind, int(code)
        if (key in self.held) != down:
            self.request("input", f"{kind} {int(code)} {'down' if down else 'up'}")
            if down:
                self.held.add(key)
            else:
                self.held.discard(key)
        return True

    def release(self):
        for kind, code in list(self.held):
            try:
                self.press(kind, code, False)
            except (OSError, RuntimeError):
                self.held.discard((kind, code))

    def close(self):
        self.release()
        if self.guard is not None:
            self.guard.close()
            self.guard = None


def window_controller(display, keymap=None):
    from maa.controller import CustomController

    def send_key(code, down):
        if keymap is not None:
            code = keymap.get(code)
            if code is None:
                return False
        return display.press("key", code, down)

    class Window(CustomController):
        def connect(self):
            return display.mapped()

        def request_uuid(self):
            return f"{display.backend}-{display.window}"

        def screencap(self):
            return display.capture()[:, :, 2::-1].copy()

        def touch_down(self, contact, x, y, pressure):
            return contact == 0 and display.motion(x, y) and display.press("button", 272, True)

        def touch_move(self, contact, x, y, pressure):
            return contact == 0 and display.motion(x, y)

        def touch_up(self, contact):
            return contact == 0 and display.press("button", 272, False)

        def click(self, x, y):
            return self.touch_down(0, x, y, 1) and self.touch_up(0)

        def swipe(self, x1, y1, x2, y2, duration):
            steps = max(1, min(600, int(duration / 16)))
            self.touch_down(0, x1, y1, 1)
            try:
                for i in range(1, steps + 1):
                    time.sleep(duration / 1000 / steps)
                    display.motion(x1 + (x2 - x1) * i / steps, y1 + (y2 - y1) * i / steps)
            finally:
                self.touch_up(0)
            return True

        def key_down(self, code):
            return send_key(code, True)

        def key_up(self, code):
            return send_key(code, False)

        def click_key(self, code):
            return self.key_down(code) and self.key_up(code)

        def scroll(self, dx, dy):
            return display.scroll(dx, dy)

        def start_app(self, intent):
            return False

        stop_app = input_text = start_app

    return Window()
