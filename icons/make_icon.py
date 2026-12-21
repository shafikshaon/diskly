"""Draws the Diskly icon (a donut gauge on a rounded square). Standard library only."""
import math, struct, sys, zlib
def png(path, n, tray=False):
    s, rows = 3, []
    def px(x, y):
        u, v = x / n - .5, y / n - .5
        r, a = math.hypot(u, v), (math.atan2(u, -v) / (2 * math.pi)) % 1
        if tray:
            on = .27 < r < .44 and (a < .68 or a > .76) or r < .11
            return (0, 0, 0, 255) if on else (0, 0, 0, 0)
        h, c = .41, .19
        dx, dy = max(abs(u) - h + c, 0), max(abs(v) - h + c, 0)
        if math.hypot(dx, dy) > c: return (0, 0, 0, 0)
        if .17 < r < .29: return (255, 255, 255, 255) if a < .68 else (120, 170, 235, 255)
        if r < .06: return (255, 255, 255, 255)
        t = v + .5
        return (int(42 - 14 * t), int(120 - 50 * t), int(214 - 50 * t), 255)
    for y in range(n):
        row = bytearray([0])
        for x in range(n):
            p = [px(x + (i + .5) / s, y + (j + .5) / s) for i in range(s) for j in range(s)]
            al = sum(q[3] for q in p)
            row += bytes([sum(q[k] * q[3] for q in p) // al if al else 0 for k in range(3)] + [al // len(p)])
        rows.append(bytes(row))
    ch = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    open(path, 'wb').write(b'\x89PNG\r\n\x1a\n' + ch(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0)) + ch(b'IDAT', zlib.compress(b''.join(rows), 9)) + ch(b'IEND', b''))
png(sys.argv[1] + '/icon.png', 512); png(sys.argv[1] + '/tray.png', 44, True)
