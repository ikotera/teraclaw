#!/usr/bin/env python3
"""横断管理の画面を、環境変数で決めた初期状態で開き、その窓だけを撮って終了させる。

    python3 scripts/s2_screenshot.py 出力.png [KEY=VALUE ...] [--wait 秒]

既定で TERACLAW_DEMO=1（gateway に繋がない）、TERACLAW_BACKGROUND=1（前面に出さない）、
設定フォルダは新しい一時フォルダ。例:
    python3 scripts/s2_screenshot.py /tmp/a.png TERACLAW_UI_SORT=project TERACLAW_UI_APPEARANCE=dark
キーボード・マウスの合成イベントは送らない。撮るのは `screencapture -o -l <窓の ID>`（その窓だけ）。
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release" / "teraclaw"
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from list_windows import windows  # noqa: E402


def main() -> int:
    args = sys.argv[1:]
    if not args:
        print(__doc__, file=sys.stderr)
        return 2
    out = Path(args[0])
    wait = 3.0
    env = dict(os.environ)
    env.pop("TERACLAW_ZEROCLAW_TOKEN", None)
    cfg = Path(tempfile.mkdtemp(prefix="teraclaw-shot-"))
    env.update({"TERACLAW_DEMO": "1", "TERACLAW_BACKGROUND": "1", "TERACLAW_CONFIG_DIR": str(cfg), "TERACLAW_QUIT_SECS": "60"})
    rest = args[1:]
    i = 0
    while i < len(rest):
        a = rest[i]
        if a == "--wait":
            wait = float(rest[i + 1])
            i += 2
            continue
        k, v = a.split("=", 1)
        env[k] = v
        i += 1
    log = open(cfg / "stderr.log", "w")
    proc = subprocess.Popen([str(BIN)], env=env, stdout=log, stderr=subprocess.STDOUT)
    try:
        wid = None
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline and wid is None:
            ws = [w for w in windows(proc.pid) if w[3] > 200 and w[4] > 200]
            if ws:
                wid = max(ws, key=lambda r: r[3] * r[4])[0]
            else:
                time.sleep(0.2)
        if wid is None:
            print("窓が見つからない", file=sys.stderr)
            return 1
        time.sleep(wait)
        subprocess.run(["screencapture", "-o", "-x", "-l", str(wid), str(out)], check=True)
        print(f"{out} (window {wid})")
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        log.close()
        err = (cfg / "stderr.log").read_text(errors="replace").strip()
        if err:
            print(err[-2000:], file=sys.stderr)
        shutil.rmtree(cfg, ignore_errors=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
