"""Exercise the default-theme scale check with generated geometric labels."""

import tempfile
import unittest
from pathlib import Path

from workers.classic import _pc_home_scale

try:
    import numpy as np
    from PIL import Image
except ImportError:
    np = Image = None


@unittest.skipUnless(np and Image, "Pillow and NumPy required")
class HomeScale(unittest.TestCase):
    def sample(self, scales):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            folder = root / "resource/template/UiTheme/Default"
            folder.mkdir(parents=True)
            frame = Image.new("RGBA", (1280, 720), "gray")
            rng = np.random.default_rng(37)
            for scale, (name, size, pos) in zip(
                scales,
                (
                    ("Terminal", (138, 80), (914, 124)),
                    ("Task", (90, 85), (736, 554)),
                    ("EnterInfrast", (85, 75), (943, 570)),
                ),
            ):
                cells = rng.integers(0, 2, (14, 18), dtype=np.uint8) * 255
                label = Image.fromarray(cells).resize(size, Image.Resampling.NEAREST)
                label.save(folder / f"{name}.png")
                frame.paste(label.resize(tuple(round(s * scale) for s in size)), pos)
            return _pc_home_scale(np.array(frame), root)

    def test_separate_ui_scale_from_frame_size(self):
        self.assertEqual(self.sample([1, 1, 1]), 100)
        self.assertEqual(self.sample([0.9, 0.9, 0.9]), 90)

    def test_require_multiple_consistent_labels(self):
        for scales in ([], [0.9], [1], [1, 0.9], [0.9, 0.9, 1]):
            with self.subTest(scales=scales):
                self.assertIsNone(self.sample(scales))
