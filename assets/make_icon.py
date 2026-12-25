"""Draws assets/rusthud.ico: a dark rounded tile with a dock bar and three cards."""
import struct, zlib, pathlib

SHAPES = [  # x0, y0, x1, y1, radius, rgb, in a 0..1 square
    (0.03, 0.03, 0.97, 0.97, 0.22, (24, 26, 32)),
    (0.18, 0.22, 0.82, 0.38, 0.07, (76, 194, 255)),
    (0.18, 0.48, 0.36, 0.78, 0.05, (232, 236, 242)),
    (0.41, 0.48, 0.59, 0.78, 0.05, (232, 236, 242)),
    (0.64, 0.48, 0.82, 0.78, 0.05, (232, 236, 242)),
]

def inside(x, y, s):
    x0, y0, x1, y1, r, _ = s
    if not (x0 <= x <= x1 and y0 <= y <= y1):
        return False
    dx = max(x0 + r - x, 0, x - (x1 - r))
    dy = max(y0 + r - y, 0, y - (y1 - r))
    return dx * dx + dy * dy <= r * r

def render(n, ss=4):
    rows = []
    for py in range(n):
        row = []
        for px in range(n):
            acc = [0, 0, 0, 0]
            for sy in range(ss):
                for sx in range(ss):
                    x, y = (px + (sx + .5) / ss) / n, (py + (sy + .5) / ss) / n
                    hit = next((s for s in reversed(SHAPES) if inside(x, y, s)), None)
                    if hit:
                        for i in range(3):
                            acc[i] += hit[5][i]
                        acc[3] += 1
            c = acc[3]
            row.append(tuple(round(v / c) for v in acc[:3]) + (round(255 * c / ss**2),) if c else (0, 0, 0, 0))
        rows.append(row)
    return rows

def bmp(rows):
    n = len(rows)
    head = struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    px = b"".join(bytes((b, g, r, a)) for row in reversed(rows) for r, g, b, a in row)
    return head + px + bytes(((n + 31) // 32 * 4) * n)

def png(rows):
    n = len(rows)
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    raw = b"".join(b"\0" + b"".join(bytes(p) for p in row) for row in rows)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")

images = [(n, (png if n == 256 else bmp)(render(n))) for n in (16, 20, 24, 32, 48, 64, 256)]
out, offset = struct.pack("<HHH", 0, 1, len(images)), 6 + 16 * len(images)
for n, data in images:
    out += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
pathlib.Path(__file__).with_name("rusthud.ico").write_bytes(out + b"".join(d for _, d in images))
