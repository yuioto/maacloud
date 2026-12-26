"""MaaCore window bridge tests, using only an in-memory synthetic display."""

import socket
import struct
import subprocess
import sys
import unittest
from contextlib import contextmanager
from unittest.mock import Mock, patch

from workers.playtools import PlayTools

try:
    import numpy as np
except ImportError:
    np = None


class Display:
    def __init__(self):
        self.frame = np.array([[[1, 2, 3, 4], [5, 6, 7, 8]]], dtype=np.uint8)
        self.events = []

    def capture(self):
        return self.frame

    def motion(self, x, y):
        self.events.append((x, y))

    def press(self, kind, code, down):
        self.events.append((kind, code, down))

    def release(self):
        self.events.append("release")


@contextmanager
def client(address):
    host, port = address.split(":")
    with socket.create_connection((host, int(port)), timeout=3) as sock:
        with sock.makefile("rb") as reply:
            sock.sendall(b"MAA\x00\x00\x04VERN\x00\x04SIZE")
            assert reply.read(12) == b"OKAY" + struct.pack("!IHH", 3, 2, 1)
            yield sock, reply


def touch(phase, x=0):
    return struct.pack("!H4sBHH", 9, b"TUCH", phase, x, 0)


class DesktopTiming(unittest.TestCase):
    @patch("workers.playtools.time")
    def test_tap_spans_frames_without_stretching_swipes(self, clock):
        device = Mock()
        bridge = PlayTools(device)
        bridge.width, bridge.height = 1280, 720
        clock.monotonic.side_effect = [0, 0.015, 0.075, 0.080, 1, 1.4, 1.4]
        bridge._touch(0, 200, 200)
        bridge._touch(3, 200, 200)
        pauses = [args[0][0] for args in clock.sleep.call_args_list]
        self.assertEqual(len(pauses), 2)
        self.assertGreater(pauses[0], 0)
        self.assertAlmostEqual(pauses[1], 0.06)
        bridge._touch(0, 400, 200)
        self.assertAlmostEqual(clock.sleep.call_args_list[2].args[0], 0.065)
        clock.sleep.reset_mock()
        bridge._touch(1, 310, 200)
        bridge._touch(3, 200, 200)
        clock.sleep.assert_not_called()
        self.assertEqual(device.press.call_count, 4)


@unittest.skipUnless(sys.platform == "linux" and np is not None, "Linux and NumPy required")
class PlayToolsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        try:
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
        except PermissionError as exc:
            raise unittest.SkipTest("loopback TCP unavailable") from exc

    def test_frames_gesture_and_single_connection(self):
        display = Display()
        with PlayTools(display) as address, client(address) as (sock, reply):
            with self.assertRaises(ConnectionRefusedError):
                socket.create_connection(sock.getpeername(), timeout=1).close()
            sock.sendall(b"\x00\x04BGR\x01\x00\x04SCRN")
            self.assertEqual(reply.read(12), struct.pack("!III", 2, 1, 6))
            self.assertEqual(reply.read(6), bytes([3, 2, 1, 7, 6, 5]))
            self.assertEqual(reply.read(12), struct.pack("!I", 8) + display.frame.tobytes())
            sock.sendall(touch(0) + touch(1, 1) + touch(3, 1))
        self.assertEqual(
            display.events,
            [(0, 0), ("button", 272, True), (1, 0), (1, 0), ("button", 272, False), "release"],
        )

    def test_invalid_input_and_interrupted_drag_release(self):
        for tail in (b"", touch(0), touch(1, 2), touch(2), b"\x00\x04TERM", b"\xff\xff"):
            display = Display()
            with self.subTest(tail=tail), self.assertRaises(RuntimeError):
                with PlayTools(display) as address, client(address) as (sock, _):
                    sock.sendall(touch(0) + tail)
            self.assertEqual(display.events, [(0, 0), ("button", 272, True), "release"])

    def test_resize_rejects_stale_coordinates(self):
        display = Display()
        with self.assertRaisesRegex(RuntimeError, "size changed"):
            with PlayTools(display) as address, client(address) as (sock, reply):
                display.frame = display.frame[:, :1]
                sock.sendall(b"\x00\x04SCRN")
                self.assertEqual(reply.read(1), b"")
        self.assertEqual(display.events, ["release"])

    def test_invalid_handshake_and_truncated_payload(self):
        for payload in (b"NOPE", b"MAA\x00\x00\x04SIZE"):
            display = Display()
            with self.subTest(payload=payload), self.assertRaises(RuntimeError):
                with PlayTools(display) as address:
                    host, port = address.split(":")
                    with socket.create_connection((host, int(port)), timeout=3) as sock:
                        sock.sendall(payload)
                        sock.shutdown(socket.SHUT_WR)
                        with sock.makefile("rb") as reply:
                            self.assertIn(reply.read(), (b"", b"OKAY"))
            self.assertEqual(display.events, ["release"])
        with self.assertRaisesRegex(RuntimeError, "truncated"):
            with PlayTools(Display()) as address, client(address) as (sock, _):
                sock.sendall(b"\x00\x09TUCH")

    def test_wrong_process_cannot_claim_bridge(self):
        with PlayTools(Display()) as address:
            probe = """
import socket, sys
with socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=2) as sock:
    try:
        sock.sendall(b"MAA\\x00")
        assert sock.recv(4) == b""
    except ConnectionResetError:
        pass
"""
            subprocess.run(
                [sys.executable, "-I", "-c", probe, address.split(":")[1]], timeout=4, check=True
            )
            with client(address):
                pass
