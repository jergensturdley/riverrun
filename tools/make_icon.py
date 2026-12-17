#!/usr/bin/env python3
"""Render Riverrun's app icon without any image library.

1024x1024 macOS-style squircle: charcoal body, white document sheet whose
lower third becomes a blue-to-teal river. Writes PNG (for .icns) plus a raw
RGBA file the Rust binary embeds for the in-app mark.

Usage: python3 tools/make_icon.py
"""
import math
import struct
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "assets"
OUT.mkdir(exist_ok=True)

SIZE = 1024
SS = 3  # supersampling per axis


def lerp(a, b, t):
    return a + (b - a) * t


def mix(c1, c2, t):
    return tuple(lerp(c1[i], c2[i], t) for i in range(3))


def over(dst, src, alpha):
    """src over dst, both premultiplied-free (straight alpha)."""
    return tuple(src[i] * alpha + dst[i] * (1 - alpha) for i in range(3))


def squircle(x, y, cx, cy, half, n=5.0):
    """True if point is inside a superellipse of exponent n."""
    dx = abs(x - cx) / half
    dy = abs(y - cy) / half
    return dx ** n + dy ** n <= 1.0


def round_rect(x, y, x0, y0, x1, y1, r):
    if x < x0 or x > x1 or y < y0 or y > y1:
        return False
    # distance to nearest corner centre
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r or (x0 + r <= x <= x1 - r) or (y0 + r <= y <= y1 - r)


def sheet_inside(x, y, s):
    """Document sheet with a folded top-right corner."""
    x0, y0, x1, y1, r, fold = s
    if x < x0 or x > x1 or y < y0 or y > y1:
        return False
    # bottom corners rounded
    if y > y1 - r:
        cx = min(max(x, x0 + r), x1 - r)
        if (x - cx) ** 2 + (y - (y1 - r)) ** 2 > r * r:
            return False
    if y < y0 + r:
        cx = min(max(x, x0 + r), x1 - r)
        if (x - cx) ** 2 + (y - (y0 + r)) ** 2 > r * r and x < x1 - fold:
            return False
    # folded corner: cut the diagonal from (x1-f, y0) to (x1, y0+f)
    if x > x1 - fold and y < y0 + fold:
        if (x - (x1 - fold)) > (y - y0):
            return False
    return True


def fold_inside(x, y, s):
    """The flap drawn on the sheet side of the diagonal cut."""
    x0, y0, x1, y1, r, fold = s
    if not (x1 - fold <= x <= x1 and y0 <= y <= y0 + fold):
        return False
    return (x - (x1 - fold)) <= (y - y0)


def wave_top(x, y, sheet):
    """River surface height at x, relative to the sheet."""
    x0, y0, x1, y1, r, fold = sheet
    w = x1 - x0
    t = (x - x0) / w
    base = y0 + (y1 - y0) * 0.58
    amp = (y1 - y0) * 0.075
    return base - math.sin(t * math.pi * 2.0) * amp


def shade(x, y):
    """Colour + alpha at one sample point."""
    body_half = 404.0
    cx = cy = SIZE / 2.0

    if not squircle(x, y, cx, cy, body_half, 4.2):
        return (0, 0, 0, 0.0)

    # --- icon body: one light direction, top to bottom
    t = (y - (cy - body_half)) / (2 * body_half)
    col = mix((60, 66, 80), (24, 27, 34), min(max(t, 0.0), 1.0))
    top_edge = y - (cy - body_half)
    if top_edge < 4:
        col = mix(col, (150, 158, 176), 0.35 * (1 - top_edge / 4))
    # hairline rim so the tile separates from any background
    if not squircle(x, y, cx, cy, body_half - 2.2, 4.2):
        col = mix(col, (176, 184, 200), 0.20)

    sheet = (cx - 178, cy - 236, cx + 178, cy + 236, 30.0, 84.0)
    in_fold = fold_inside(x, y, sheet)

    if in_fold:
        # flap on the sheet side of the cut, with a seam along the diagonal
        ft = (y - sheet[1]) / sheet[5]
        flap = mix((232, 237, 246), (206, 214, 228), min(max(ft, 0.0), 1.0))
        d = abs((x - (sheet[2] - sheet[5])) - (y - sheet[1])) / math.sqrt(2)
        if d < 2.6:
            flap = mix(flap, (160, 171, 190), 0.8 * (1 - d / 2.6))
        return (flap[0], flap[1], flap[2], 1.0)

    if sheet_inside(x, y, sheet):
        pt = (y - sheet[1]) / (sheet[3] - sheet[1])
        page = mix((255, 255, 255), (240, 245, 252), min(max(pt, 0.0), 1.0))

        surface = wave_top(x, y, sheet)
        if y > surface:
            depth = (y - surface) / max(1.0, sheet[3] - surface)
            col = mix((24, 132, 255), (46, 210, 216), min(max(depth, 0.0), 1.0))
            if y - surface < 8:
                col = mix(col, (214, 246, 255), 0.45)
        else:
            col = page

        # page edge: keeps the sheet readable against the dark body
        near = min(
            abs(x - sheet[0]), abs(x - sheet[2]), abs(y - sheet[1]), abs(y - sheet[3])
        )
        if near < 2.5:
            col = mix(col, (12, 14, 18), 0.22 * (1 - near / 2.5))
    return (col[0], col[1], col[2], 1.0)


def render():
    buf = bytearray(SIZE * SIZE * 4)
    inv = 1.0 / (SS * SS)
    for py in range(SIZE):
        for px in range(SIZE):
            r = g = b = a = 0.0
            for sy in range(SS):
                for sx in range(SS):
                    x = px + (sx + 0.5) / SS
                    y = py + (sy + 0.5) / SS
                    cr, cg, cb, ca = shade(x, y)
                    r += cr * ca
                    g += cg * ca
                    b += cb * ca
                    a += ca
            if a > 0:
                r = r / a
                g = g / a
                b = b / a
            o = (py * SIZE + px) * 4
            buf[o] = int(max(0, min(255, r)))
            buf[o + 1] = int(max(0, min(255, g)))
            buf[o + 2] = int(max(0, min(255, b)))
            buf[o + 3] = int(max(0, min(255, a * inv * 255)))
    return buf


def write_png(path, rgba, w, h):
    raw = bytearray()
    stride = w * 4
    for y in range(h):
        raw.append(0)
        raw.extend(rgba[y * stride:(y + 1) * stride])

    def chunk(tag, data):
        out = struct.pack(">I", len(data)) + tag + data
        return out + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )
    path.write_bytes(png)


def crop(rgba, src, x0, y0, w, h):
    out = bytearray(w * h * 4)
    for y in range(h):
        src_row = ((y0 + y) * src + x0) * 4
        out[y * w * 4:(y + 1) * w * 4] = rgba[src_row:src_row + w * 4]
    return out


def downscale(rgba, src, dst):
    factor = src // dst
    out = bytearray(dst * dst * 4)
    for y in range(dst):
        for x in range(dst):
            r = g = b = a = 0
            for dy in range(factor):
                for dx in range(factor):
                    o = ((y * factor + dy) * src + (x * factor + dx)) * 4
                    r += rgba[o]
                    g += rgba[o + 1]
                    b += rgba[o + 2]
                    a += rgba[o + 3]
            n = factor * factor
            o = (y * dst + x) * 4
            out[o] = r // n
            out[o + 1] = g // n
            out[o + 2] = b // n
            out[o + 3] = a // n
    return out


if __name__ == "__main__":
    big = render()
    write_png(OUT / "icon-1024.png", big, SIZE, SIZE)
    small = downscale(big, SIZE, 256)
    (OUT / "icon-256.rgba").write_bytes(bytes(small))
    # tight crop for the in-app mark: strip the macOS dock padding
    pad = 6
    tight = crop(big, SIZE, 108 - pad, 108 - pad, 808 + pad * 2, 808 + pad * 2)
    tight = downscale(tight, 808 + pad * 2, 256)
    (OUT / "icon-tight.rgba").write_bytes(bytes(tight))
    write_png(OUT / "icon-256.png", small, 256, 256)
    print("wrote", OUT / "icon-1024.png", OUT / "icon-256.rgba")
