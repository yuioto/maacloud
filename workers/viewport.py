"""Map a fixed desktop window to MaaCore's 1280 by 720 coordinate system."""


class MaaViewport:
    width, height = 1280, 720

    def __init__(self, source, *, allow_input=False):
        self.source = source
        self.allow_input = allow_input
        self.size = None

    def capture(self):
        import numpy as np
        from PIL import Image

        frame = self.source.capture()
        h, w, channels = frame.shape
        if channels != 4 or frame.dtype != "uint8" or not w or not h:
            raise ValueError("invalid window frame")
        if self.size is None:
            self.size = w, h
            scale = min(self.width / w, self.height / h)
            self.w, self.h = max(1, round(w * scale)), max(1, round(h * scale))
            self.left = (self.width - self.w) // 2
            self.top = (self.height - self.h) // 2
        if self.size != (w, h):
            raise RuntimeError("window size changed")
        if self.size == (self.width, self.height):
            return frame
        image = Image.fromarray(frame).resize((self.w, self.h), Image.Resampling.BILINEAR)
        if (self.w, self.h) != (self.width, self.height):
            canvas = Image.new("RGBA", (self.width, self.height), "black")
            canvas.paste(image, (self.left, self.top))
            image = canvas
        return np.asarray(image)

    def motion(self, x, y):
        if not self.allow_input or not self.size:
            raise PermissionError("window input disabled")
        x, y = x - self.left, y - self.top
        if not (0 <= x < self.w and 0 <= y < self.h):
            raise ValueError("touch in window padding")
        w, h = self.size
        return self.source.motion(int((x + 0.5) * w / self.w), int((y + 0.5) * h / self.h))

    def press(self, kind, code, down):
        if not self.allow_input or not self.size:
            raise PermissionError("window input disabled")
        return self.source.press(kind, code, down)

    def release(self):
        self.source.release()
