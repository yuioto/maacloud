"""Test local X11 capture and directed input on a private rrwl + Xwayland display."""

import json
import os
import select
import socket
import struct
import subprocess as sp
import tempfile
import time
from contextlib import closing, contextmanager
from pathlib import Path
from unittest.mock import patch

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


def native_test():
    if "MAACLOUD_LIB_TEST" in os.environ:
        return Path(os.environ["MAACLOUD_LIB_TEST"]).resolve()
    args = ["cargo", "test", "--locked", "--lib", "--release", "--no-run", "--message-format=json"]
    built = sp.check_output(args, cwd=ROOT, text=True)
    for line in built.splitlines():
        target = json.loads(line)
        if target.get("executable") and target["target"]["name"] == "maacloud":
            return Path(target["executable"])
    raise RuntimeError("missing test executable")


if __name__ == "__main__":
    binary = native_test()
    with isolated_display():
        name = "native::display::x11::tests::pinned_x11_windows"
        out = sp.check_output(
            [binary, "--ignored", "--exact", name],
            env=dict(os.environ, MAACLOUD_TEST_X11="1"),
            timeout=30,
            text=True,
        )
        assert "1 passed" in out, out
        print(out)
