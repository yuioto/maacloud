"""Test local X11 capture and directed input on a private rrwl + Xwayland display."""

import os
import select
import socket
import struct
import subprocess as sp
import sys
import tempfile
import time
import unittest
from contextlib import closing, contextmanager
from pathlib import Path
from unittest.mock import patch

import numpy as np
from Xlib import X, display, xauth

ROOT = Path(__file__).resolve().parents[1]
RRWL = Path(os.getenv("RRWL_BIN", ROOT.parent / "rrwl/target/release/rrwl")).resolve()


@contextmanager
def running(*args, **options):
    with sp.Popen(args, **options) as process:
        try:
            yield process
        finally:
            process.terminate()
            try:
                process.wait(timeout=4)
            except sp.TimeoutExpired:
                process.kill()


@contextmanager
def isolated_display():
    with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        for key in ("DISPLAY", "WAYLAND_SOCKET", "RRWL_SOCKET", "RRWL_9P_SOCKET"):
            os.environ.pop(key, None)
        # A local Xauthority cookie with a blank number lets Xwayland pick a free display.
        auth = root / "Xauthority"
        fields = (socket.gethostname().encode(), b"", b"MIT-MAGIC-COOKIE-1", os.urandom(16))
        auth.write_bytes(
            struct.pack(">H", xauth.FamilyLocal)
            + b"".join(struct.pack(">H", len(field)) + field for field in fields)
        )
        os.environ.update(
            HOME=folder,
            XDG_RUNTIME_DIR=folder,
            XAUTHORITY=str(auth),
            RRWL_INSTANCE="x11",
            RRWL_LAYOUT="fullscreen",
            WAYLAND_DISPLAY="wayland-rrwl-x11",
        )
        with running(RRWL, "serve", "1280", "720") as server:
            until = time.monotonic() + 5
            while not (root / os.environ["WAYLAND_DISPLAY"]).exists():
                if server.poll() is not None or time.monotonic() >= until:
                    raise RuntimeError("rrwl did not start")
                time.sleep(0.05)
            args = ["Xwayland", "-geometry", "1280x720", "-displayfd", "1"]
            if "RRWL_RENDER_NODE" not in os.environ:
                args.append("-shm")
            with running(*args, "-nolisten", "tcp", "-auth", auth, stdout=sp.PIPE) as xwayland:
                if not select.select([xwayland.stdout], [], [], 8)[0]:
                    raise TimeoutError("Xwayland startup")
                number = xwayland.stdout.readline().strip()
                if not number.isdigit() or xwayland.poll() is not None:
                    raise RuntimeError("Xwayland did not report a display")
                os.environ["DISPLAY"] = ":" + number.decode()
                with closing(display.Display()) as connection:
                    if (
                        "RRWL_RENDER_NODE" in os.environ
                        and "DRI3" not in connection.list_extensions()
                    ):
                        raise RuntimeError("GPU test requires Xwayland DRI3")
                    yield connection


def window(connection, x, title, color):
    mask = X.ButtonPressMask | X.ButtonReleaseMask | X.PointerMotionMask
    win = connection.screen().root.create_window(
        x,
        80,
        320,
        240,
        0,
        X.CopyFromParent,
        X.InputOutput,
        X.CopyFromParent,
        background_pixel=color,
        event_mask=mask | X.KeyPressMask | X.KeyReleaseMask,
    )
    win.set_wm_name(title)
    win.map()
    return win


def drain(connection):
    connection.sync()
    events = [connection.next_event() for _ in range(connection.pending_events())]
    # XWayland can broadcast keyboard map changes as the seat initializes.
    return [event for event in events if event.type != X.MappingNotify]


class DirectedWindow(unittest.TestCase):
    def test_window_extending_beyond_output(self):
        with isolated_display() as connection, patch.object(sys, "path", [str(ROOT), *sys.path]):
            from workers.x11 import X11Window

            target = window(connection, -40, "Overhang", 0x648512)
            connection.sync()
            with closing(X11Window({"x11": {"title": "Overhang"}})) as view:
                self.assertEqual(view.capture().shape, (240, 320, 4))
                target.clear_area()
                gc = target.create_gc(foreground=0xE7A250)
                target.fill_rectangle(gc, 0, 0, 24, 24)
                connection.sync()
                frame = view.capture()
                self.assertEqual(frame[8, 8].tolist(), [231, 162, 80, 255])
                self.assertEqual(frame[80, 80].tolist(), [100, 133, 18, 255])
                target.unmap()
                target.map()
                connection.sync()
                with self.assertRaisesRegex(RuntimeError, "changed"):
                    view.capture()

    def test_pinned_window_and_geometry(self):
        with isolated_display() as connection, patch.object(sys, "path", [str(ROOT), *sys.path]):
            from workers.x11 import X11Window

            title = "Duplicate title"
            target = window(connection, 80, title, 0xA42326)
            target.set_wm_class("fixture", "First")
            target.change_property(
                connection.intern_atom("_NET_WM_PID"), connection.intern_atom("CARDINAL"), 32, [7]
            )
            other = window(connection, 540, title, 0xCB4508)
            connection.sync()
            cfg = {"x11": {"title": title, "class": "First", "pid": 7, "id": target.id}}
            for key, wrong in (
                ("title", "Duplicate"),
                ("class", "Second"),
                ("pid", 8),
                ("id", other.id),
            ):
                with self.assertRaises(RuntimeError):
                    X11Window({"x11": {**cfg["x11"], key: wrong}})
            with closing(X11Window(cfg)) as view:
                self.assertEqual(view.capture()[80, 80].tolist(), [0xA4, 0x23, 0x26, 255])
                target.configure(width=321)
                connection.sync()
                with self.assertRaisesRegex(RuntimeError, "changed"):
                    view.capture()

    def test_capture_and_input(self):
        with isolated_display() as connection, patch.object(sys, "path", [str(ROOT), *sys.path]):
            from workers.x11 import X11Window

            title = "Unique title"
            target = window(connection, 80, title, 0x124386)
            other = window(connection, 540, "Other", 0xCB4508)
            connection.sync()
            for win in (target, other):
                self.assertEqual(win.get_attributes().map_state, X.IsViewable)
            cfg = {"x11": {"title": title}}
            with closing(X11Window(cfg)) as viewer:
                frame = viewer.capture()
                self.assertEqual(frame.shape, (240, 320, 4))
                self.assertEqual(frame.dtype, np.uint8)
                self.assertEqual(frame[60, 120].tolist(), [0x12, 0x43, 0x86, 255])
                with self.assertRaises(PermissionError):
                    viewer.motion(20, 30)
                with self.assertRaises(PermissionError):
                    viewer.press("button", 272, True)

            cfg["x11"]["input"] = True
            with closing(X11Window(cfg)) as control:
                control.motion(20, 30)
                control.press("button", 272, True)
                control.press("button", 272, False)
                control.press("button", 272, True)
                control.release()
                events = drain(connection)
                self.assertEqual(
                    [e.type for e in events],
                    [X.MotionNotify] + [X.ButtonPress, X.ButtonRelease] * 2,
                )
                for e in events:
                    self.assertTrue(e.send_event)
                    self.assertEqual(e.window.id, target.id)
                    self.assertEqual((e.event_x, e.event_y), (20, 30))
                self.assertTrue(all(e.detail == 1 for e in events[1:]))
                control.press("key", 30, True)
                control.release()
                keys = drain(connection)
                self.assertEqual([e.type for e in keys], [X.KeyPress, X.KeyRelease])
                self.assertTrue(all(e.window.id == target.id and e.detail == 38 for e in keys))
                with self.assertRaises(ValueError):
                    control.motion(320, 0)

                other.set_wm_name(title)
                connection.sync()
                with self.assertRaises(RuntimeError):
                    X11Window(cfg)
                other.unmap()
                connection.sync()
                with closing(X11Window(cfg)) as unique:
                    self.assertEqual(unique.capture()[60, 120].tolist(), [0x12, 0x43, 0x86, 255])
                other.map()
                # The other window now matches. Existing handles must never switch targets.
                for change in (lambda: target.set_wm_name("Renamed"), target.destroy):
                    change()
                    connection.sync()
                    with self.assertRaises(RuntimeError):
                        control.capture()
                    with self.assertRaises(RuntimeError):
                        control.motion(20, 30)
            with self.assertRaises(RuntimeError):
                control.capture()
            self.assertFalse(drain(connection))


if __name__ == "__main__":
    unittest.main()
