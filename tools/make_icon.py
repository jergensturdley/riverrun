#!/usr/bin/env python3
"""Draw Riverrun's app icon and menu bar glyphs (needs numpy; iconutil makes the .icns).

The mark is a folder with a river running through it. The river is cut out of the folder and
turns solid where it leaves it, so the whole thing is two colours. Everything is a signed
distance field, so each size is drawn for its own pixels instead of being scaled down.

Writes into assets/:
  icon-1024.png, Riverrun.iconset/, Riverrun.icns   the app icon
  icon-tight.rgba                                   256x256 RGBA, the mark inside the app
  tray-{watching,paused,alert}.a8                   44x44 alpha, macOS tints these

Usage: python3 tools/make_icon.py
"""
import struct
import subprocess
import zlib
from pathlib import Path

import numpy as np

OUT = Path(__file__).resolve().parent.parent / "assets"

DEEP = ((22, 112, 90), (8, 58, 48))         # tile, top to bottom
PALE = ((250, 253, 250), (214, 236, 226))   # folder and outflow, top to bottom


# ---------- shapes: negative inside, in the units of the drawing ----------

def box(x, y, x0, y0, x1, y1, r):
    dx = np.abs(x - (x0 + x1) / 2) - (x1 - x0) / 2 + r
    dy = np.abs(y - (y0 + y1) / 2) - (y1 - y0) / 2 + r
    return np.hypot(np.maximum(dx, 0), np.maximum(dy, 0)) + np.minimum(np.maximum(dx, dy), 0) - r


def squircle(x, y, half, n=5.0):
    u, v = np.abs(x) / half, np.abs(y) / half
    d = (u ** n + v ** n) ** (1 / n)
    return (d - 1) * half


def folder(x, y):
    """Folder in a box of about 2 x 1.5 around the origin."""
    tab = box(x, y, -1.0, -0.76, -0.12, 0.2, 0.15)
    # the tab slopes down into the body
    slope = ((x + 0.30) * 0.80 + (y + 0.76) * -0.60)
    tab = np.maximum(tab, slope)
    body = box(x, y, -1.0, -0.52, 1.0, 0.76, 0.17)
    return np.minimum(tab, body)


def river(x, y, y0, y1, w0, w1, sway):
    """A stream from y0 to y1 that meanders and widens towards the viewer."""
    t = np.linspace(0, 1, 260)
    py = y0 + (y1 - y0) * t
    px = sway * (0.35 + 0.65 * t) * np.sin(t * np.pi * 2.15 + 0.35)
    r = (w0 + (w1 - w0) * t ** 1.35) / 2
    d = np.full(x.shape, 1e9, dtype=np.float32)
    for cx, cy, cr in zip(px, py, r):
        np.minimum(d, np.hypot(x - cx, y - cy) - cr, out=d)
    return d


def cover(d, px):
    """Distance to coverage, with a one-pixel soft edge."""
    return np.clip(0.5 - d / px, 0, 1)


def grid(n, span):
    """Pixel centres of an n x n canvas that is `span` units wide, origin in the middle."""
    c = (np.arange(n, dtype=np.float32) + 0.5) / n * span - span / 2
    return np.meshgrid(c, c)


# ---------- app icon ----------

def app_icon(n):
    k = 4 if n <= 64 else 2 if n <= 512 else 1
    s = n * k
    x, y = grid(s, 1024)
    px = 1024 / s
    small = n <= 32
    tile = squircle(x, y, 412)
    scale = 292 if small else 262
    fx, fy = x / scale, (y + (34 if small else 46)) / scale
    f = folder(fx, fy) * scale
    w = (0.20, 0.62) if small else (0.12, 0.60)
    r = river(fx, fy, -0.62, 1.75, w[0], w[1], 0.30) * scale
    inside, water = cover(f, px), cover(r, px)
    # counterchange: folder minus river, plus river minus folder
    ink = inside * (1 - water) + water * (1 - inside) * (fy > 0)
    ink = ink * cover(tile, px)

    t = np.clip((y + 412) / 824, 0, 1)[..., None]
    ramp = lambda c: np.array(c[0]) * (1 - t) + np.array(c[1]) * t
    rgb = ramp(DEEP)
    # a thin light rim at the top edge keeps the tile off dark backgrounds
    rim = cover(np.abs(tile + 3) - 3, px) * np.clip(-y / 412, 0, 1) * 0.22
    rgb = rgb + (255 - rgb) * rim[..., None]
    rgb = rgb * (1 - ink[..., None]) + ramp(PALE) * ink[..., None]
    a = cover(tile, px)
    out = np.dstack([rgb * a[..., None], a * 255])
    out = out.reshape(n, k, n, k, 4).mean((1, 3))
    alpha = out[..., 3:] / 255
    out[..., :3] = np.where(alpha > 0, out[..., :3] / np.maximum(alpha, 1e-6), 0)
    return np.clip(out + 0.5, 0, 255).astype(np.uint8)


# ---------- menu bar ----------

def tray(state):
    """22pt canvas at 2x. The shape changes with the state, because the colour can't."""
    n, k = 44, 8
    x, y = grid(n * k, 22)
    px = 22 / (n * k)
    scale = 8.1
    fx, fy = x / scale, y / scale
    f = folder(fx, fy) * scale
    if state == "paused":
        a = cover(np.abs(f + 0.75) - 0.75, px)  # outline: nothing is flowing
        bars = np.minimum(box(x, y, -2.6, -2.1, -0.9, 3.9, 0.5), box(x, y, 0.9, -2.1, 2.6, 3.9, 0.5))
        a = np.maximum(a, cover(bars, px))
    else:
        a = cover(f, px) * (1 - cover(river(fx, fy, -0.75, 1.0, 0.20, 0.46, 0.26) * scale, px))
    if state == "alert":
        d = np.hypot(x - 6.4, y - 4.3)
        a *= 1 - cover(d - 5.4, px)
        mark = np.minimum(box(x, y, 5.6, 1.4, 7.2, 5.1, 0.8), np.hypot(x - 6.4, y - 6.7) - 0.95)
        a = np.maximum(a, cover(d - 4.2, px) * (1 - cover(mark, px)))
    return np.clip(a.reshape(n, k, n, k).mean((1, 3)) * 255 + 0.5, 0, 255).astype(np.uint8)


# ---------- files ----------

def write_png(path, px):
    h, w = px.shape[:2]
    raw = b"".join(b"\0" + row.tobytes() for row in px)

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


if __name__ == "__main__":
    iconset = OUT / "Riverrun.iconset"
    iconset.mkdir(parents=True, exist_ok=True)
    sizes = {n: app_icon(n) for n in (16, 32, 64, 128, 256, 512, 1024)}
    for pt in (16, 32, 128, 256, 512):
        write_png(iconset / f"icon_{pt}x{pt}.png", sizes[pt])
        write_png(iconset / f"icon_{pt}x{pt}@2x.png", sizes[pt * 2])
    write_png(OUT / "icon-1024.png", sizes[1024])
    subprocess.run(["iconutil", "-c", "icns", iconset, "-o", OUT / "Riverrun.icns"], check=True)

    # the mark inside the app: the tile without its Dock padding
    tight = app_icon(1024)[92:932, 92:932]
    i = (np.arange(256) * 840 / 256).astype(int)
    cell = [tight[a:a + 4, :][:, (i[:, None] + np.arange(4)).clip(0, 839)].astype(float).mean((0, 2)) for a in i]
    (OUT / "icon-tight.rgba").write_bytes(np.array(cell).astype(np.uint8).tobytes())
    for state in ("watching", "paused", "alert"):
        (OUT / f"tray-{state}.a8").write_bytes(tray(state).tobytes())
    print("wrote", OUT)
