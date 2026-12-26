"""Check aspect fit and inverse mapping for the classic desktop controller."""

import unittest
from unittest.mock import Mock

from workers.viewport import MaaViewport

try:
    import numpy as np
    from PIL import Image
except ImportError:
    np = Image = None


@unittest.skipUnless(np and Image, "Pillow and NumPy required")
class ViewportTests(unittest.TestCase):
    def setUp(self):
        self.source = Mock()
        self.view = MaaViewport(self.source, allow_input=True)

    def test_identity_and_read_only(self):
        pixels = np.zeros((720, 1280, 4), dtype=np.uint8)
        self.source.capture.return_value = pixels
        view = MaaViewport(self.source)
        self.assertIs(view.capture(), pixels)
        with self.assertRaises(PermissionError):
            view.motion(50, 50)
        with self.assertRaises(PermissionError):
            view.press("button", 272, True)
        self.source.motion.assert_not_called()
        self.source.press.assert_not_called()

    def test_tall_window(self):
        self.source.capture.return_value = np.full((1920, 3072, 4), 255, dtype=np.uint8)
        frame = self.view.capture()
        self.assertEqual(frame.shape, (720, 1280, 4))
        self.assertEqual(frame[0, 63].tolist(), [0, 0, 0, 255])
        self.assertTrue(frame[:, 64:-64].all())
        for x in (63, 1216):
            with self.assertRaisesRegex(ValueError, "padding"):
                self.view.motion(x, 20)
        self.source.motion.assert_not_called()
        self.view.motion(435, 401)
        self.source.motion.assert_called_once_with(990, 1070)
        self.view.press("button", 272, True)
        self.source.press.assert_called_once_with("button", 272, True)
        self.view.release()
        self.source.release.assert_called_once()

    def test_wide_window_and_resize(self):
        self.source.capture.return_value = np.zeros((240, 640, 4), dtype=np.uint8)
        self.view.capture()
        with self.assertRaisesRegex(ValueError, "padding"):
            self.view.motion(0, 119)
        self.view.motion(1279, 599)
        self.source.motion.assert_called_once_with(639, 239)
        self.source.capture.return_value = np.zeros((100, 100, 4), dtype=np.uint8)
        with self.assertRaisesRegex(RuntimeError, "size changed"):
            self.view.capture()
