"""One locally selected X11 / XWayland window. No desktop capture or launcher."""

import threading


class X11Window:
    def __init__(self, cfg):
        from Xlib import X, display, error

        spec = cfg["x11"]
        if not isinstance(spec.get("title"), str) or not spec["title"].strip():
            raise ValueError("an exact X11 window title is required")
        self.lock = threading.RLock()
        self.input = spec.get("input") is True
        self.held = set()
        self.pos = None
        self.dpy = display.Display()
        try:
            self.root = self.dpy.screen().root
            self.name_atom = self.dpy.intern_atom("_NET_WM_NAME")
            self.pid_atom = self.dpy.intern_atom("_NET_WM_PID")
            clients = self.root.get_full_property(
                self.dpy.intern_atom("_NET_CLIENT_LIST"), X.AnyPropertyType
            )
            windows = (
                [self.dpy.create_resource_object("window", int(i)) for i in clients.value]
                if clients is not None
                else self.root.query_tree().children
            )
            found = []
            for win in windows:
                try:
                    if spec.get("id", win.id) != win.id or self._title(win) != spec["title"]:
                        continue
                    if win.get_attributes().map_state != X.IsViewable:
                        continue
                    if "pid" in spec and self._pid(win) != spec["pid"]:
                        continue
                    if "class" in spec and spec["class"] not in (win.get_wm_class() or ()):
                        continue
                    found.append(win)
                except (error.XError, UnicodeError):
                    continue
            if len(found) != 1:
                raise RuntimeError(f"expected one matching X11 window, found {len(found)}")
            self.win = found[0]
            self.window = self.win.id
            self.title = spec["title"]
            self.pid = self._pid(self.win)
            self.wm_class = self.win.get_wm_class()
            self.win.change_attributes(event_mask=X.StructureNotifyMask)
            g = self.win.get_geometry()
            self.width, self.height = g.width, g.height
            if g.depth not in (24, 32) or not (0 < g.width <= 4096 and 0 < g.height <= 4096):
                raise ValueError("unsupported X11 window size or depth")
            self._check()
        except BaseException:
            self.dpy.close()
            raise

    def _title(self, win):
        return win.get_full_text_property(self.name_atom) or win.get_wm_name()

    def _pid(self, win):
        prop = win.get_full_property(self.pid_atom, 0)
        return int(prop.value[0]) if prop and len(prop.value) else None

    def _check(self):
        from Xlib import X, error

        if self.dpy is None:
            raise RuntimeError("X11 window closed")
        try:
            g = self.win.get_geometry()
            while self.dpy.pending_events():
                if self.dpy.next_event().type == X.DestroyNotify:
                    self.window = None
            if (
                not self.window
                or (g.width, g.height) != (self.width, self.height)
                or self.win.get_attributes().map_state != X.IsViewable
                or self._title(self.win) != self.title
                or self._pid(self.win) != self.pid
                or self.win.get_wm_class() != self.wm_class
            ):
                raise RuntimeError("X11 target changed or is no longer visible")
        except error.XError as exc:
            raise RuntimeError("X11 target unavailable") from exc

    def capture(self):
        import numpy as np
        from Xlib import X, error

        with self.lock:
            self._check()
            try:
                frame = self.win.get_image(0, 0, self.width, self.height, X.ZPixmap, 0xFFFFFFFF)
            except error.XError as exc:
                raise RuntimeError("cannot read X11 window") from exc
            pixels = np.frombuffer(frame.data, dtype=np.uint8).reshape(self.height, self.width, 4)
            rgba = np.empty_like(pixels)
            rgba[:, :, :3] = pixels[:, :, 2::-1]
            rgba[:, :, 3] = 255
            return rgba

    def _send(self, event, detail, mask):
        from Xlib import X

        if not self.input:
            raise PermissionError("X11 input disabled by local policy")
        self._check()
        x, y = self.pos or (0, 0)
        loc = self.root.translate_coords(self.win, x, y)
        state = X.Button1Mask if ("button", 272) in self.held else 0
        for keys, flag in [
            ((29, 97), X.ControlMask),
            ((42, 54), X.ShiftMask),
            ((56, 100), X.Mod1Mask),
        ]:
            if any(("key", code) in self.held for code in keys):
                state |= flag
        # Never move the host pointer, change focus or fall back to global input.
        self.win.send_event(
            event(
                detail=detail,
                state=state,
                time=X.CurrentTime,
                root=self.root,
                window=self.win,
                child=X.NONE,
                root_x=loc.x,
                root_y=loc.y,
                event_x=x,
                event_y=y,
                same_screen=1,
            ),
            event_mask=mask,
        )
        self.dpy.sync()
        return True

    def motion(self, x, y):
        from Xlib import X, protocol

        with self.lock:
            if not (0 <= x < self.width and 0 <= y < self.height):
                raise ValueError("point outside X11 window")
            self.pos = int(x), int(y)
            return self._send(protocol.event.MotionNotify, 0, X.PointerMotionMask)

    def press(self, kind, code, down):
        from Xlib import X, protocol

        with self.lock:
            key = kind, code
            if (key in self.held) == down:
                return True
            if kind == "button" and code == 272 and self.pos is not None:
                event = protocol.event.ButtonPress if down else protocol.event.ButtonRelease
                self._send(event, 1, X.ButtonPressMask if down else X.ButtonReleaseMask)
            elif kind == "key" and 1 <= code <= 247:
                event = protocol.event.KeyPress if down else protocol.event.KeyRelease
                self._send(event, code + 8, X.KeyPressMask if down else X.KeyReleaseMask)
            else:
                raise ValueError("unsupported X11 input")
            if down:
                self.held.add(key)
            else:
                self.held.remove(key)
            return True

    def release(self):
        with self.lock:
            for kind, code in list(self.held):
                try:
                    self.press(kind, code, False)
                except (OSError, RuntimeError):
                    self.held.discard((kind, code))

    def close(self):
        with self.lock:
            if self.dpy is not None:
                self.release()
                self.dpy.close()
                self.dpy = None
