"""Read visible staffing from the two tested Chinese PC base views."""


def _staff_digit(mask, height):
    import numpy as np

    rows, cols = np.nonzero(mask)
    if not len(rows):
        return
    digit = mask[rows.min() : rows.max() + 1, cols.min() : cols.max() + 1]
    h, w = digit.shape
    if not (0.18 <= h / height <= 0.24 and 0.22 <= digit.mean() <= 0.68):
        return
    # In this font, the lower strokes of 0, 2 and 3 occupy both sides,
    # the left side or the right side respectively. 1 has a narrow stem.
    if 0.33 <= w / h <= 0.55 and digit.sum(0).max() >= 0.9 * h:
        return 1
    if not 0.57 <= w / h <= 0.85:
        return
    for end in (digit[:3], digit[-3:]):
        if end.any(0).mean() < 0.6:
            return
    lower = digit[round(h * 0.61) : round(h * 0.82)]
    left, _, right = [s.any(1).mean() for s in np.array_split(lower, 3, 1)]
    if left >= 0.7 and right >= 0.7:
        return 0
    if left >= 0.7 and right <= 0.3:
        return 2
    if right >= 0.7 and left <= 0.3:
        return 3


def _card_count(tile):
    import numpy as np

    h, w = tile.shape[:2]
    ink = (tile.max(2) > 139) & (np.ptp(tile, axis=2) > 68)
    # Relative positions in the standard and zoomed-out station cards.
    level = ink[round(0.18 * h) : round(0.4 * h), round(0.53 * w) : round(0.65 * w)]
    if any(part.mean() < 0.41 for part in np.array_split(level, 3, 1)):
        return
    icon = ink[round(0.67 * h) : round(0.90 * h), round(0.755 * w) : round(0.786 * w)]
    capacity = tile[round(0.735 * h) : round(0.90 * h), round(0.92 * w) : round(0.967 * w)]
    if not (0.45 < icon.mean() < 0.92 and 0.18 < (capacity.mean(2) > 90).mean() < 0.55):
        return
    number = ink[round(0.645 * h) : round(0.9 * h), round(0.797 * w) : round(0.87 * w)]
    return _staff_digit(number, h)


def visible_production(frame):
    """Only report readable level-three factories and trading posts."""
    import numpy as np

    if frame.shape != (720, 1280, 4):
        return []
    r, g, b = frame[:, :, :3].transpose(2, 0, 1)
    colors = {
        "Mfg": (r > 223) & (g > 164) & (g < 237) & (b < 48),
        "Trade": (r < 93) & (g > 159) & (b >= 216),
    }
    # The station grid scrolls horizontally. Locate each card by its solid
    # left stripe, then check all three level marks, the person and capacity.
    for tops, w, h, stripe in (((261, 367, 473), 197, 90, 20), ((289, 365, 441), 141, 64, 14)):
        rooms = []
        for floor, y in enumerate(tops, 1):
            for kind, mask in colors.items():
                solid = mask[y : y + h].sum(0) > 0.78 * h
                edges = np.nonzero(np.diff(np.r_[False, solid, False]))[0]
                for a, e in zip(edges[::2], edges[1::2]):
                    x = (a + e - stripe) // 2
                    if not (0.7 * stripe <= e - a <= 1.1 * stripe and 0 <= x <= 1280 - w):
                        continue
                    tile = frame[y : y + h, x : x + w, :3]
                    count = _card_count(tile)
                    if count is not None:
                        rooms.append((floor, kind, count))
        if 2 <= len(rooms) <= 9:
            return rooms
    return []


def report_production(capture):
    # A single partial frame during a pan is not reliable. Never move the
    # camera, open rooms or manipulate staff in order to get another view.
    rooms = visible_production(capture())
    if not rooms or rooms != visible_production(capture()):
        return False
    missing = sum(3 - count for _, _, count in rooms)
    print(f"MaaCore base view shows {len(rooms)} level 3 production rooms and {missing} possible vacancies")
    for floor, kind, count in rooms:
        if count != 3:
            name = "Factory" if kind == "Mfg" else "Trading Post"
            print(f"MaaCore base floor {floor} {name} {count}/3 needs review")
    return True
