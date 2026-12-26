"""Generated shapes only. No game captures or external asset files."""

import io
import unittest
from contextlib import redirect_stdout

from workers.staffing import report_production, visible_production

try:
    import numpy as np
except ImportError:
    np = None


@unittest.skipUnless(np, "NumPy required")
class Staffing(unittest.TestCase):
    def overview(self, compact=True):
        frame = np.zeros((720, 1280, 4), dtype=np.uint8)
        if compact:
            y, w, h, step, bar = 289, 141, 64, 151, 14
            left, top, width, height, pen = 113, 43, 9, 14, 2
        else:
            y, w, h, step, bar = 261, 197, 90, 212, 20
            left, top, width, height, pen = 158, 61, 12, 19, 2
        for count in range(4):
            x = 70 + count * step
            row = y if count < 2 else y + round(step / 2)
            tile = frame[row : row + h, x : x + w, :3]
            color = (255, 205, 0) if count < 2 else (40, 200, 245)
            tile[:, :bar] = color
            for pos in (0.54, 0.58, 0.62):
                tile[
                    round(h * 0.20) : round(h * 0.38), round(w * pos) : round(w * (pos + 0.03))
                ] = color
            tile[top : top + height, round(w * 0.755) : round(w * 0.78)] = color
            maximum = tile[round(h * 0.74) : round(h * 0.89), round(w * 0.92) : round(w * 0.96)]
            maximum[[0, len(maximum) // 2, -1]] = 140
            maximum[:, -1] = 140
            glyph = tile[top : top + height, left : left + width]
            if count == 1:
                glyph[:, 4 : 4 + pen] = color
                glyph[-pen:, 2 : width - 1] = color
                continue
            glyph[:pen] = glyph[-pen:] = color
            glyph[: height // 2, -pen:] = color
            if count == 0:
                glyph[:, :pen] = glyph[:, -pen:] = color
            else:
                glyph[height // 2 : height // 2 + pen] = color
                side = slice(0, pen) if count == 2 else slice(-pen, None)
                glyph[height // 2 :, side] = color
        return frame

    def test_both_layouts_and_horizontal_scrolling(self):
        expected = [(1, "Mfg", 0), (1, "Mfg", 1), (2, "Trade", 2), (2, "Trade", 3)]
        for compact in (True, False):
            frame = self.overview(compact)
            self.assertEqual(visible_production(frame), expected)
            self.assertEqual(visible_production(np.roll(frame, 56, axis=1)), expected)

    def test_incomplete_cards_and_wrong_layouts(self):
        frame = self.overview()
        for y, x in ((302, 145), (332, 176), (333, 182), (336, 200)):
            broken = frame.copy()
            broken[y : y + 18, x : x + 14] = 0
            self.assertEqual(len(visible_production(broken)), 3)
        frame[:, 212:] = 0
        self.assertFalse(visible_production(frame))
        self.assertFalse(visible_production(frame[::2, ::2]))

    def test_report_requires_agreement_and_only_counts_visible_rooms(self):
        frame = self.overview()
        output = io.StringIO()
        with redirect_stdout(output):
            self.assertFalse(report_production(iter([frame, np.zeros_like(frame)]).__next__))
            self.assertFalse(output.getvalue())
            self.assertTrue(report_production(lambda: frame))
        self.assertIn("6 possible vacancies", output.getvalue())
        self.assertIn("Factory 0/3", output.getvalue())
        self.assertIn("Trading Post 2/3", output.getvalue())
