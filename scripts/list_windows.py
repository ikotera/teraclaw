#!/usr/bin/env python3
"""指定したプロセスの窓（CGWindowID・位置・大きさ・題名）を並べる。`screencapture -o -l <ID>` で
その窓だけを撮るのに使う（画面全体を撮らないので、ほかのアプリの個人的な内容が写らない）。

    python3 scripts/list_windows.py <pid>       # 1 行に1つ: id x y w h 題名
    python3 scripts/list_windows.py <pid> --id  # 一番大きい窓の ID だけ

標準ライブラリ（ctypes）で CoreGraphics の CGWindowListCopyWindowInfo を呼ぶ。Swift・pyobjc は使わない。
キーボード・マウスの合成イベントは送らない（読むだけ）。
"""

from __future__ import annotations

import ctypes
import ctypes.util
import sys

cf = ctypes.CDLL(ctypes.util.find_library("CoreFoundation"))
cg = ctypes.CDLL(ctypes.util.find_library("CoreGraphics"))

CFIndex = ctypes.c_long
cf.CFArrayGetCount.restype = CFIndex
cf.CFArrayGetCount.argtypes = [ctypes.c_void_p]
cf.CFArrayGetValueAtIndex.restype = ctypes.c_void_p
cf.CFArrayGetValueAtIndex.argtypes = [ctypes.c_void_p, CFIndex]
cf.CFDictionaryGetValue.restype = ctypes.c_void_p
cf.CFDictionaryGetValue.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
cf.CFNumberGetValue.restype = ctypes.c_bool
cf.CFNumberGetValue.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p]
cf.CFStringCreateWithCString.restype = ctypes.c_void_p
cf.CFStringCreateWithCString.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_uint32]
cf.CFStringGetCString.restype = ctypes.c_bool
cf.CFStringGetCString.argtypes = [ctypes.c_void_p, ctypes.c_char_p, CFIndex, ctypes.c_uint32]
cf.CFRelease.argtypes = [ctypes.c_void_p]
cg.CGWindowListCopyWindowInfo.restype = ctypes.c_void_p
cg.CGWindowListCopyWindowInfo.argtypes = [ctypes.c_uint32, ctypes.c_uint32]

UTF8 = 0x08000100
K_NUMBER_SINT64 = 4
K_NUMBER_DOUBLE = 13
OPTION_ALL = 0  # kCGWindowListOptionAll（隠れた窓も含む）


def cfstr(s: str) -> int:
    return cf.CFStringCreateWithCString(None, s.encode(), UTF8)


def num(d: int, key: str, kind: int = K_NUMBER_SINT64) -> float | None:
    k = cfstr(key)
    v = cf.CFDictionaryGetValue(d, k)
    cf.CFRelease(k)
    if not v:
        return None
    if kind == K_NUMBER_DOUBLE:
        out = ctypes.c_double()
    else:
        out = ctypes.c_int64()
    if not cf.CFNumberGetValue(v, kind, ctypes.byref(out)):
        return None
    return out.value


def text(d: int, key: str) -> str:
    k = cfstr(key)
    v = cf.CFDictionaryGetValue(d, k)
    cf.CFRelease(k)
    if not v:
        return ""
    buf = ctypes.create_string_buffer(1024)
    return buf.value.decode(errors="replace") if cf.CFStringGetCString(v, buf, 1024, UTF8) else ""


def windows(pid: int) -> list[tuple[int, float, float, float, float, str]]:
    arr = cg.CGWindowListCopyWindowInfo(OPTION_ALL, 0)
    res = []
    try:
        for i in range(cf.CFArrayGetCount(arr)):
            d = cf.CFArrayGetValueAtIndex(arr, i)
            if num(d, "kCGWindowOwnerPID") != pid:
                continue
            if num(d, "kCGWindowLayer") != 0:
                continue
            k = cfstr("kCGWindowBounds")
            b = cf.CFDictionaryGetValue(d, k)
            cf.CFRelease(k)
            x = y = w = h = 0.0
            if b:
                x = num(b, "X", K_NUMBER_DOUBLE) or 0.0
                y = num(b, "Y", K_NUMBER_DOUBLE) or 0.0
                w = num(b, "Width", K_NUMBER_DOUBLE) or 0.0
                h = num(b, "Height", K_NUMBER_DOUBLE) or 0.0
            wid = int(num(d, "kCGWindowNumber") or 0)
            res.append((wid, x, y, w, h, text(d, "kCGWindowName")))
    finally:
        cf.CFRelease(arr)
    return res


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    ws = windows(int(sys.argv[1]))
    if "--id" in sys.argv[2:]:
        if not ws:
            return 1
        print(max(ws, key=lambda r: r[3] * r[4])[0])
        return 0
    for wid, x, y, w, h, name in ws:
        print(f"{wid} {x:.0f} {y:.0f} {w:.0f} {h:.0f} {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
