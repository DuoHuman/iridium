#!/usr/bin/env python3
"""Redraws the orb of assets/icon.png (128 px) at 1024 px for the macOS icon.

Shape and colours were measured on the original; stdlib only.
    python3 tools/gen_icon.py   ->  assets/icon-macos-1024.png
"""
import math, pathlib, struct, zlib

SIZE = 1024
RADIUS = 430.0  # leaves the margin other Dock icons have
UNIT = RADIUS / 61.0  # one pixel of the 128 px original

def ramp(x, stops):
    if x <= stops[0][0]:
        return stops[0][1:]
    for (x0, *a), (x1, *b) in zip(stops, stops[1:]):
        if x <= x1:
            t = (x - x0) / (x1 - x0)
            return [p + (q - p) * t for p, q in zip(a, b)]
    return stops[-1][1:]

SHADE = [(34, 70, 98, 82), (40, 65, 91, 76), (56, 46, 70, 56), (72, 30, 53, 40), (84, 23, 44, 32)]
SHINE = [(0, 174, 198, 164), (16, 141, 164, 136), (34, 104, 127, 103)]

def pixel(x, y):
    # coordinates of the original
    u, v = 64 + (x - SIZE / 2) / UNIT, 64 + (y - SIZE / 2) / UNIT
    alpha = min(max((61.0 - math.hypot(u - 64, v - 64)) * UNIT + 0.5, 0.0), 1.0)
    if alpha == 0:
        return (0, 0, 0, 0)
    d = math.hypot(u - 40.5, v - 40.5)
    inside = min(max((34.0 - d) * UNIT + 0.5, 0.0), 1.0)
    base, shine = ramp(d, SHADE), ramp(d, SHINE)
    rgb = [round(b + (s - b) * inside) for b, s in zip(base, shine)]
    return (*rgb, round(alpha * 255))

def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

raw = b"".join(b"\0" + bytes(c for x in range(SIZE) for c in pixel(x + 0.5, y + 0.5)) for y in range(SIZE))
out = pathlib.Path(__file__).resolve().parent.parent / "assets" / "icon-macos-1024.png"
out.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
