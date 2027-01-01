#!/usr/bin/env python3
"""Generate PastePigeon app icons without external image libraries.

Renders a 256x256 RGBA master with 2x supersampling, then box-downsamples to
128x128 and 32x32 and writes a PNG-compressed Windows .ico (256x256).
"""
import os
import struct
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ICON_DIR = os.path.join(ROOT, "apps", "windows", "src-tauri", "icons")
MASTER = 256


def clamp(v, lo=0.0, hi=1.0):
    return lo if v < lo else hi if v > hi else v


def mix(a, b, t):
    return a + (b - a) * t


def in_rrect(x, y, x0, y0, x1, y1, radius):
    cx = x0 + radius if x < x0 + radius else (x1 - radius if x > x1 - radius else x)
    cy = y0 + radius if y < y0 + radius else (y1 - radius if y > y1 - radius else y)
    dx, dy = x - cx, y - cy
    return dx * dx + dy * dy <= radius * radius


def sample(x, y):
    """x, y in 0..128 icon design units. Returns (r, g, b, a)."""
    if not in_rrect(x, y, 4, 4, 124, 124, 26):
        return (0, 0, 0, 0)

    # Diagonal gradient indigo (#4338ca) -> cyan (#0891b2).
    t = clamp((x + y) / 256.0)
    r, g, b = mix(0x43, 0x08, t), mix(0x38, 0x91, t), mix(0xCA, 0xB2, t)

    def over(color, alpha):
        nonlocal r, g, b
        if alpha > 0:
            r, g, b = mix(r, color[0], alpha), mix(g, color[1], alpha), mix(b, color[2], alpha)

    # Soft top-left highlight.
    d = ((x - 30) ** 2 + (y - 26) ** 2) ** 0.5
    over((255, 255, 255), clamp(1.0 - d / 46.0) * 0.16)

    # Clipboard sheet.
    if in_rrect(x, y, 34, 30, 94, 106, 11):
        over((248, 250, 252), 1.0)
        over((148, 163, 184), clamp((y - 70) / 36.0) * 0.10)

    # Clip tab.
    if in_rrect(x, y, 50, 19, 78, 37, 7):
        over((49, 46, 129), 1.0)
        if in_rrect(x, y, 56, 24, 72, 29, 2.5):
            over((199, 210, 254), 1.0)

    # Text lines.
    for y0, x1 in ((52, 82), (66, 82), (80, 72)):
        if in_rrect(x, y, 46, y0, x1, y0 + 7, 3.5):
            over((79, 70, 229), 1.0)

    # Teal check badge.
    d = ((x - 89) ** 2 + (y - 99) ** 2) ** 0.5
    if d <= 11:
        over((13, 148, 136), 1.0)

    def seg(px, py, ax, ay, bx, by, half_w):
        vx, vy = bx - ax, by - ay
        wx, wy = px - ax, py - ay
        tt = clamp((wx * vx + wy * vy) / (vx * vx + vy * vy))
        dx, dy = px - (ax + tt * vx), py - (ay + tt * vy)
        return dx * dx + dy * dy <= half_w * half_w

    if seg(x, y, 83, 99, 87.5, 103.5, 1.9) or seg(x, y, 87.5, 103.5, 95.5, 94.5, 1.9):
        over((255, 255, 255), 1.0)

    return (int(r + 0.5), int(g + 0.5), int(b + 0.5), 255)


def render_master(size=MASTER, ss=2):
    pixels = bytearray()
    scale = 128.0 / size
    for py in range(size):
        pixels.append(0)  # PNG filter type 0
        for px in range(size):
            ar = ag = ab = aa = 0
            for sy in range(ss):
                for sx in range(ss):
                    r, g, b, a = sample((px + (sx + 0.5) / ss) * scale, (py + (sy + 0.5) / ss) * scale)
                    ar += r * a
                    ag += g * a
                    ab += b * a
                    aa += a
            n = ss * ss
            if aa == 0:
                pixels.extend((0, 0, 0, 0))
            else:
                pixels.extend((ar // aa, ag // aa, ab // aa, aa // n))
    return pixels


def downsample(pixels, size, factor):
    out_size = size // factor
    out = bytearray()
    for y in range(out_size):
        out.append(0)
        for x in range(out_size):
            ar = ag = ab = aa = 0
            for dy in range(factor):
                row = (y * factor + dy) * (size * 4 + 1) + 1
                for dx in range(factor):
                    i = row + (x * factor + dx) * 4
                    r, g, b, a = pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]
                    ar += r * a
                    ag += g * a
                    ab += b * a
                    aa += a
            count = factor * factor
            if aa == 0:
                out.extend((0, 0, 0, 0))
            else:
                out.extend((ar // aa, ag // aa, ab // aa, aa // count))
    return out_size, bytes(out)


def write_png(path, size, raw):
    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def png_bytes(size, raw):
    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def main():
    os.makedirs(ICON_DIR, exist_ok=True)
    master = render_master()
    write_png(os.path.join(ICON_DIR, "32x32.png"), *downsample(master, MASTER, 8))
    write_png(os.path.join(ICON_DIR, "128x128.png"), *downsample(master, MASTER, 2))
    write_png(os.path.join(ICON_DIR, "128x128@2x.png"), MASTER, bytes(master))
    ico_png = png_bytes(MASTER, bytes(master))
    header = struct.pack("<HHH", 0, 1, 1)
    entry = struct.pack("<BBBBHHII", 0, 0, 0, 0, 1, 32, len(ico_png), 22)
    with open(os.path.join(ICON_DIR, "icon.ico"), "wb") as f:
        f.write(header + entry + ico_png)
    print("icons written to", ICON_DIR)


if __name__ == "__main__":
    main()
