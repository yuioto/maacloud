"""Local MaaCore PlayTools v3 endpoint for a single, already bound display."""

import os
import socket
import struct
import threading
import time
from contextlib import suppress


def _own_tcp_peer(peer):
    """Only trust an established TCP connection whose other end we also own."""
    source, target = peer.getpeername(), peer.getsockname()
    for fd in os.listdir("/proc/self/fd"):
        try:
            if not os.readlink("/proc/self/fd/" + fd).startswith("socket:"):
                continue
            with socket.fromfd(int(fd), socket.AF_INET, socket.SOCK_STREAM) as local:
                if (
                    local.getsockopt(socket.SOL_SOCKET, socket.SO_PROTOCOL) == socket.IPPROTO_TCP
                    and local.getsockname() == source
                    and local.getpeername() == target
                ):
                    return True
        except OSError:
            continue
    return False


class PlayTools:
    """One connection per worker. Keep this context alive through AsstDestroy."""

    def __init__(self, display):
        self.display = display
        self.check_frame = None
        self.closing = threading.Event()
        self.peer = self.error = None
        self.pressed = False
        self.move_after = 0.0

    def __enter__(self):
        self.listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        try:
            self.listener.bind(("127.0.0.1", 0))
            self.listener.listen(1)
            self.listener.settimeout(0.1)
            port = self.listener.getsockname()[1]
            self.thread = threading.Thread(target=self._serve, daemon=True)
            self.thread.start()
            return f"127.0.0.1:{port}"
        except BaseException:
            self.listener.close()
            raise

    def __exit__(self, exc_type, *_):
        self.closing.set()
        self.thread.join(0.2)
        if self.peer is not None:
            with suppress(OSError):
                self.peer.shutdown(socket.SHUT_RDWR)
        self.thread.join(6)
        if exc_type is None:
            if self.thread.is_alive():
                raise RuntimeError("window bridge did not stop")
            if self.error:
                raise RuntimeError(f"window bridge: {self.error}") from self.error

    def _serve(self):
        try:
            with self.listener:
                while not self.closing.is_set():
                    try:
                        peer, _ = self.listener.accept()
                    except TimeoutError:
                        continue
                    with peer:
                        if not _own_tcp_peer(peer):
                            continue
                        self.peer = peer
                        self.listener.close()
                        with peer.makefile("rb") as stream:
                            self._exchange(stream)
                        break
        except Exception as error:
            self.error = error
        finally:
            try:
                self.display.release()
            except Exception as error:
                self.error = self.error or error

    def _exchange(self, stream):
        # MaaCore Controller/PlayToolsController.cpp: all integers are big-endian.
        if stream.read(4) != b"MAA\0":
            raise ValueError("invalid PlayTools handshake")
        self.peer.sendall(b"OKAY")
        if stream.read(6) != b"\x00\x04VERN":
            raise ValueError("expected VERN")
        self.peer.sendall(struct.pack("!I", 3))
        if stream.read(6) != b"\x00\x04SIZE":
            raise ValueError("expected SIZE")
        frame = self.display.capture()
        self.height, self.width, channels = frame.shape
        if (
            channels != 4
            or frame.dtype != "uint8"
            or not 0 < self.width <= 65535
            or not 0 < self.height <= 65535
            or frame.nbytes > 0xFFFFFFFF
        ):
            raise ValueError("invalid window frame")
        del frame
        self.peer.sendall(struct.pack("!HH", self.width, self.height))
        while True:
            header = stream.read(2)
            if not header and not self.pressed:
                return
            if header not in (b"\x00\x04", b"\x00\x09"):
                raise ValueError("invalid or interrupted request")
            request = stream.read(header[1])
            if len(request) != header[1]:
                raise ValueError("truncated request")
            if request in (b"BGR\x01", b"SCRN"):
                self._send_frame(request == b"BGR\x01")
            elif len(request) == 9 and request.startswith(b"TUCH"):
                self._touch(*struct.unpack("!BHH", request[4:]))
            else:
                raise ValueError("unsupported PlayTools command")

    def _send_frame(self, bgr):
        frame = self.display.capture()
        if frame.shape != (self.height, self.width, 4) or frame.dtype != "uint8":
            raise ValueError("window format or size changed")
        if check := self.check_frame:
            check(frame)
        if bgr:
            frame = frame[:, :, 2::-1]
            self.peer.sendall(struct.pack("!III", self.width, self.height, frame.nbytes))
        else:
            self.peer.sendall(struct.pack("!I", frame.nbytes))
        self.peer.sendall(frame.tobytes())

    def _touch(self, phase, x, y):
        expected = (1, 3) if self.pressed else (0,)
        if phase not in expected:
            raise ValueError("invalid touch sequence")
        if x >= self.width or y >= self.height:
            raise ValueError("touch outside window")
        if phase == 0 and self.move_after:
            # Keep the release over the old target until the game has seen
            # it, especially when MaaCore sends several selections at once.
            remaining = self.move_after - time.monotonic()
            if remaining > 0:
                time.sleep(remaining)
        if self.display.motion(x, y) is False:
            raise RuntimeError("window motion failed")
        if phase != 1:
            # A desktop game can poll the pointer once per frame. PlayTools
            # may deliver down and up in the same TCP read.
            if phase == 0:
                time.sleep(0.045)
            else:
                remaining = self.release_after - time.monotonic()
                if remaining > 0:
                    time.sleep(remaining)
            self.pressed = phase == 0
            if self.display.press("button", 272, self.pressed) is False:
                raise RuntimeError("window button failed")
            if self.pressed:
                self.release_after = time.monotonic() + 0.075
            else:
                self.move_after = time.monotonic() + 0.070
