#!/usr/bin/env python3
"""teraclaw のアイコン（1024×1024 の PNG）を描く。標準ライブラリだけを使う（Swift・画像ライブラリ不要）。

    python3 scripts/make_icon.py 出力.png

図柄: 角丸の四角（紺から青緑のグラデーション）に、layout.svg の窓の配置（左の列・C・D/E・F と
下端の帯）を白い角丸の区画で描く。scripts/bundle.sh が sips・iconutil で icns にする。
"""

from __future__ import annotations

import struct
import sys
import zlib

SIZE = 1024


def rounded_rect_alpha(x: float, y: float, x0: float, y0: float, x1: float, y1: float, r: float) -> float:
    """点 (x, y) が角丸の四角の中にあるときの被覆率（0〜1、縁は 1 px でなめらかにする）。"""
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    dx, dy = x - cx, y - cy
    d = (dx * dx + dy * dy) ** 0.5 - r  # 縁からの距離（内側が負）
    if x < x0 + r or x > x1 - r or y < y0 + r or y > y1 - r:
        return min(max(0.5 - d, 0.0), 1.0)
    # 角でない所は辺からの距離
    edge = min(x - x0, x1 - x, y - y0, y1 - y)
    return min(max(edge + 0.5, 0.0), 1.0)


def main() -> int:
    if len(sys.argv) != 2:
        print("使い方: make_icon.py 出力.png", file=sys.stderr)
        return 2
    out = sys.argv[1]
    # macOS のアイコンの格子: 1024 の中に 824 の角丸の四角（余白 100）
    m = 100.0
    bg = (m, m, SIZE - m, SIZE - m, 185.0)
    top = (24, 38, 74)  # 紺
    bottom = (18, 120, 132)  # 青緑
    # 窓の中の区画（layout.svg の比を 824 の中に置く）
    ix0, iy0, ix1, iy1 = 190.0, 250.0, 834.0, 760.0
    w = ix1 - ix0
    cols = [0.21, 0.30, 0.31, 0.18]  # 左・C・D/E・F の幅の比（合計 1）
    gap = 14.0
    panels: list[tuple[float, float, float, float, float]] = []
    x = ix0
    status_h = 26.0
    body_bottom = iy1 - status_h - gap
    for i, f in enumerate(cols):
        cw = w * f - (gap if i < len(cols) - 1 else 0)
        if i == 0:  # 左列: A（2 割）と B
            ah = (body_bottom - iy0) * 0.22
            panels.append((x, iy0, x + cw, iy0 + ah, 16.0))
            panels.append((x, iy0 + ah + gap, x + cw, body_bottom, 16.0))
        elif i == 2:  # D（7 割）と E
            dh = (body_bottom - iy0) * 0.70
            panels.append((x, iy0, x + cw, iy0 + dh, 16.0))
            panels.append((x, iy0 + dh + gap, x + cw, body_bottom, 16.0))
        else:
            panels.append((x, iy0, x + cw, body_bottom, 16.0))
        x += cw + gap
    panels.append((ix0, iy1 - status_h, ix1, iy1, 10.0))  # G
    # 窓の上端の信号機の3つの点
    dots = [(ix0 + 18 + k * 34.0, iy0 - 44.0) for k in range(3)]

    rows = bytearray()
    for py in range(SIZE):
        rows.append(0)  # 行ごとのフィルタ（なし）
        t = py / (SIZE - 1)
        base = tuple(int(top[k] + (bottom[k] - top[k]) * t) for k in range(3))
        for px_ in range(SIZE):
            xf, yf = px_ + 0.5, py + 0.5
            a = rounded_rect_alpha(xf, yf, *bg)
            if a <= 0.0:
                rows += b"\x00\x00\x00\x00"
                continue
            r, g, b = base
            cover = 0.0
            if ix0 - 2 <= xf <= ix1 + 2 and iy0 - 2 <= yf <= iy1 + 2:
                for (x0, y0, x1, y1, rr) in panels:
                    if x0 - 2 <= xf <= x1 + 2 and y0 - 2 <= yf <= y1 + 2:
                        cover = max(cover, rounded_rect_alpha(xf, yf, x0, y0, x1, y1, rr))
            for (dx, dy) in dots:
                d = ((xf - dx) ** 2 + (yf - dy) ** 2) ** 0.5
                cover = max(cover, min(max(12.5 - d, 0.0), 1.0))
            if cover > 0.0:
                white = 0.93
                r = int(r + (255 * white - r) * cover)
                g = int(g + (255 * white - g) * cover)
                b = int(b + (255 * white - b) * cover)
            rows += bytes((r, g, b, int(255 * a)))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(rows), 9))
    png += chunk(b"IEND", b"")
    with open(out, "wb") as f:
        f.write(png)
    return 0


if __name__ == "__main__":
    sys.exit(main())
