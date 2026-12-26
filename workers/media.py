"""Signed offers grant a bounded view or control session to a DTLS peer."""

from typing import TYPE_CHECKING

# These helpers are embedded together by the Rust host.
if TYPE_CHECKING:
    from workers.display import Display
    from workers.x11 import X11Window

import asyncio
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

from aiortc import (
    RTCConfiguration,
    RTCIceServer,
    RTCPeerConnection,
    RTCSessionDescription,
    VideoStreamTrack,
)
from av import VideoFrame


class Android:
    def __init__(self, cfg):
        self.adb = [cfg.get("adb", "adb"), "-s", cfg["serial"]]
        self.down = None

    def capture(self):
        import io

        import numpy as np
        from PIL import Image

        data = subprocess.check_output([*self.adb, "exec-out", "screencap", "-p"], timeout=4)
        return np.array(Image.open(io.BytesIO(data)).convert("RGBA"))

    def event(self, evt, x, y):
        if evt == "down":
            self.down = (x, y, time.monotonic())
        if evt == "up" and self.down:
            a, b, start = self.down
            self.down = None
            ms = min(2000, max(50, int((time.monotonic() - start) * 1000)))
            cmd = ["tap", a, b] if (x, y) == (a, b) and ms < 500 else ["swipe", a, b, x, y, ms]
            subprocess.run([*self.adb, "shell", "input", *map(str, cmd)], timeout=5, check=True)

    def release(self):
        self.down = None

    close = release


async def main():
    msg = json.load(sys.stdin)
    cfg, job = msg["local"], msg["job"]
    control = job.get("control") is True and cfg.get("allow_control") is True
    source = {"adb": Android, "rrwl": Display, "x11": X11Window}[cfg["video"]](cfg)
    if isinstance(source, X11Window):
        control = control and source.input
    servers = [RTCIceServer(urls=cfg["stun"])] if cfg.get("stun") else []
    pc = RTCPeerConnection(RTCConfiguration(iceServers=servers))
    done = asyncio.Event()
    for sig in (signal.SIGINT, signal.SIGTERM):
        if os.name == "posix":
            asyncio.get_running_loop().add_signal_handler(sig, done.set)
    size = [0, 0]

    class Screen(VideoStreamTrack):
        async def recv(self):
            pts, base = await self.next_timestamp()
            try:
                pixels = await asyncio.to_thread(source.capture)
                size[:] = pixels.shape[:2]
                frame = VideoFrame.from_ndarray(pixels, format="rgba")
                if isinstance(source, X11Window) and max(size) > 1280:
                    # Keep original coordinates for input. Bound encoder cost on HiDPI displays.
                    w, h = [max(2, round(n * 640 / max(size)) * 2) for n in reversed(size)]
                    frame = frame.reformat(width=w, height=h, format="yuv420p")
            except Exception:
                done.set()
                raise
            frame.pts, frame.time_base = pts, base
            return frame

    @pc.on("connectionstatechange")
    async def changed():
        if pc.connectionState in ("failed", "closed", "disconnected"):
            done.set()

    @pc.on("datachannel")
    def channel(dc):
        if not control or dc.label != "input":
            dc.close()
            return

        @dc.on("close")
        def close():
            done.set()

        @dc.on("message")
        def message(data):
            if not isinstance(data, str) or len(data) > 256 or not size[0]:
                return
            try:
                e = json.loads(data)
                kind = e["type"]
                if kind == "release":
                    source.release()
                elif kind == "key" and not isinstance(source, Android):
                    code = int(e["code"])
                    if 1 <= code <= 255:
                        source.press("key", code, e["down"] is True)
                elif kind in ("move", "down", "up"):
                    x, y = (int(float(e[k]) * (n - 1)) for k, n in zip(("x", "y"), reversed(size)))
                    if not (0 <= x < size[1] and 0 <= y < size[0]):
                        return
                    if isinstance(source, Android):
                        source.event(kind, x, y)
                    else:
                        source.motion(x, y)
                        if kind != "move":
                            source.press("button", 272, kind == "down")
            except (
                ValueError,
                OverflowError,
                TypeError,
                KeyError,
                OSError,
                RuntimeError,
                subprocess.SubprocessError,
            ):
                source.release()

    try:
        await asyncio.to_thread(source.capture)
        await pc.setRemoteDescription(RTCSessionDescription(sdp=job["sdp"], type="offer"))
        pc.addTrack(Screen())
        await pc.setLocalDescription(await pc.createAnswer())
        tmp = Path(msg["id"] + ".tmp")
        tmp.write_text(json.dumps({"sdp": pc.localDescription.sdp, "control": control}))
        tmp.replace(tmp.with_suffix(".answer"))
        await asyncio.wait_for(done.wait(), timeout=300)
    except asyncio.TimeoutError:
        pass
    finally:
        source.close()
        await pc.close()


asyncio.run(main())
