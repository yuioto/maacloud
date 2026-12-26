"""One locally selected X11 / XWayland window. No desktop capture or launcher."""

import threading


class XcbFrames:
    """Use a native GetImage reply to avoid quadratic copying of large frames."""

    def __init__(self, display_name):
        from cffi import FFI

        ffi = self.ffi = FFI()
        ffi.cdef("""
            typedef struct { unsigned int sequence; } xcb_get_image_cookie_t;
            void *xcb_connect(const char *, int *);
            int xcb_connection_has_error(void *);
            void xcb_disconnect(void *);
            xcb_get_image_cookie_t xcb_get_image(void *, uint8_t, uint32_t, int16_t, int16_t,
                                                 uint16_t, uint16_t, uint32_t);
            void *xcb_get_image_reply(void *, xcb_get_image_cookie_t, void **);
            int xcb_get_image_data_length(const void *);
            uint8_t *xcb_get_image_data(const void *);
            void free(void *);
        """)
        self.xcb = xcb = ffi.dlopen("libxcb.so.1")
        self.free = ffi.dlopen(None).free
        self.conn = xcb.xcb_connect(display_name.encode(), ffi.NULL)
        if xcb.xcb_connection_has_error(self.conn):
            self.close()
            raise RuntimeError("XCB display unavailable")

    def close(self):
        self.xcb.xcb_disconnect(self.conn)

    def read(self, window, w, h, border=0):
        import numpy as np
        from Xlib import X

        xcb, ffi = self.xcb, self.ffi
        cookie = xcb.xcb_get_image(self.conn, X.ZPixmap, window, border, border, w, h, 0xFFFFFFFF)
        reply = xcb.xcb_get_image_reply(self.conn, cookie, ffi.NULL)
        if not reply:
            raise OSError("cannot read X11 drawable")
        try:
            size = xcb.xcb_get_image_data_length(reply)
            if size != w * h * 4:
                raise ValueError("unexpected X11 pixel format")
            data = ffi.buffer(xcb.xcb_get_image_data(reply), size)
            pixels = np.frombuffer(data, dtype=np.uint8).reshape(h, w, 4)
            rgba = np.empty_like(pixels)
            for i in range(3):
                rgba[:, :, i] = pixels[:, :, 2 - i]
            rgba[:, :, 3] = 255
            return rgba
        finally:
            self.free(reply)


class X11Window:
    backend = "x11"

    def __init__(self, cfg):
        from Xlib import X, display, error

        spec = cfg["x11"]
        if not isinstance(spec.get("title"), str) or not spec["title"].strip():
            raise ValueError("an exact X11 window title is required")
        self.lock = threading.RLock()
        self.input = spec.get("input") is True
        self.held = set()
        self.pos = None
        self.pixmap = None
        try:
            self.dpy = display.Display()
        except (error.DisplayError, error.ConnectionClosedError) as exc:
            raise RuntimeError("X11 display unavailable") from exc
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
            self.border = g.border_width
            if g.depth not in (24, 32) or not (0 < g.width <= 4096 and 0 < g.height <= 4096):
                raise ValueError("unsupported X11 window size or depth")
            self._check()
            self.frames = XcbFrames(self.dpy.get_display_name())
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
                if self.dpy.next_event().type in (X.DestroyNotify, X.UnmapNotify):
                    self.window = None
            if (
                not self.window
                or (g.width, g.height) != (self.width, self.height)
                or g.border_width != self.border
                or self.win.get_attributes().map_state != X.IsViewable
                or self._title(self.win) != self.title
                or self._pid(self.win) != self.pid
                or self.win.get_wm_class() != self.wm_class
            ):
                raise RuntimeError("X11 target changed or is no longer visible")
        except (error.XError, error.ConnectionClosedError) as exc:
            raise RuntimeError("X11 target unavailable") from exc

    def mapped(self):
        with self.lock:
            self._check()
            return True

    def scroll(self, dx, dy):
        return False

    def _backing_pixmap(self):
        # GetImage on a window may fail when even one edge lies off screen.
        # A Composite pixmap belongs to this window and includes its border.
        from Xlib import error
        from Xlib.ext import composite

        if not self.dpy.has_extension(composite.extname):
            raise RuntimeError("X11 Composite unavailable, move the whole window on screen")
        self.dpy.composite_query_version()
        caught = error.CatchError()
        self.win.composite_redirect_window(composite.RedirectAutomatic, onerror=caught)
        pixmap = self.win.composite_name_window_pixmap(onerror=caught)
        self.dpy.sync()
        if caught.get_error():
            raise RuntimeError("cannot read X11 window backing pixmap")
        return pixmap

    def capture(self):
        with self.lock:
            self._check()
            if self.pixmap is None:
                try:
                    rgba = self.frames.read(self.window, self.width, self.height)
                except OSError:
                    self._check()
                    self.pixmap = self._backing_pixmap()
            if self.pixmap is not None:
                rgba = self.frames.read(self.pixmap.id, self.width, self.height, self.border)
            self._check()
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
        from Xlib import error

        with self.lock:
            for kind, code in list(self.held):
                try:
                    self.press(kind, code, False)
                except (OSError, RuntimeError, error.ConnectionClosedError, error.XError):
                    self.held.discard((kind, code))

    def close(self):
        from Xlib import error

        with self.lock:
            if self.dpy is not None:
                try:
                    self.release()
                finally:
                    self.frames.close()
                    try:
                        self.dpy.close()
                    except error.ConnectionClosedError:
                        pass
                    self.dpy = None
