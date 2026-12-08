#!/usr/bin/env python3
"""S0: teraclaw-app（GPUI）の計測用の画面を起動し、メモリ・CPU・初回描画を測る。

    cargo build -p teraclaw-app --release
    python3 scripts/s0_gpui_measure.py [empty list stream editor] [--out results.json]

アプリは `teraclaw measure <モード>` で起動する（引数なしの起動は S2 からの本来の画面）。
各モードで次を行い、最後に必ずプロセスを終了させる（アプリ側にも TERACLAW_QUIT_SECS の保険を渡す）。
  t=0      起動（TERACLAW_LAUNCH_NS に起動直前の時刻を渡し、初回描画の時間をアプリが出す）
  t=10s    vmmap --summary の Physical footprint（起動後 10 秒）
  t=10〜20s ps -o time= の増分（無操作時の CPU）
  t=22s    アプリが自動の操作（スクロール・流し込み）を始める。終わるまでの CPU を測る
  終了+3s  Physical footprint（操作の後）、続く 10 秒の CPU（操作の後の無操作時）
初回描画の時間は、別に各モードを --first-frame 回（既定 5）起動して中央値と最大を取る（1回目はディスクの
キャッシュ等で遅く出やすいため）。
キーボード・マウスの合成イベントは送らない（操作はアプリの中のタイマーで行う）。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release" / "teraclaw"
START_SECS = 22.0
ACTIVITY_TIMEOUT = 180.0


def cpu_seconds(pid: int) -> float | None:
    """ps -o time= の累積 CPU 時間（秒）。"""
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True)
    s = out.stdout.strip()
    if not s:
        return None
    parts = s.split(":")
    total = 0.0
    for p in parts:
        total = total * 60 + float(p)
    return total


def footprint_mb(pid: int) -> dict[str, float | None]:
    """vmmap --summary の Physical footprint（現在値とピーク、MB）。"""
    out = subprocess.run(["vmmap", "--summary", str(pid)], capture_output=True, text=True)
    res: dict[str, float | None] = {"now": None, "peak": None}
    for line in out.stdout.splitlines():
        m = re.match(r"Physical footprint( \(peak\))?:\s+([\d.]+)([KMG])", line.strip())
        if not m:
            continue
        val = float(m.group(2)) * {"K": 1 / 1024, "M": 1.0, "G": 1024.0}[m.group(3)]
        res["peak" if m.group(1) else "now"] = round(val, 1)
    return res


def wait_until(t0: float, secs: float) -> None:
    d = t0 + secs - time.monotonic()
    if d > 0:
        time.sleep(d)


def read_stats(log: Path) -> list[str]:
    try:
        return [l for l in log.read_text(errors="replace").splitlines() if l.startswith("TERACLAW_STAT")]
    except FileNotFoundError:
        return []


def parse_kv(line: str) -> dict[str, str]:
    return dict(kv.split("=", 1) for kv in line.split() if "=" in kv)


def run_mode(mode: str, workdir: Path, extra_env: dict[str, str]) -> dict:
    log = workdir / f"{mode}.stderr.log"
    env = dict(os.environ)
    env.update(
        {
            "TERACLAW_MEASURE": "1",
            "TERACLAW_START_SECS": str(START_SECS),
            "TERACLAW_RUN_SECS": "15",
            "TERACLAW_QUIT_SECS": "300",  # 台本が落ちても 5 分で自分で終わる
        }
    )
    env.update(extra_env)
    env["TERACLAW_LAUNCH_NS"] = str(time.time_ns())
    t0 = time.monotonic()
    with log.open("w") as f:
        proc = subprocess.Popen([str(BIN), "measure", mode], stdout=f, stderr=subprocess.STDOUT, env=env)
    res: dict = {"mode": mode, "pid": proc.pid, "env": extra_env}
    try:
        wait_until(t0, 10)
        res["footprint_10s_mb"] = footprint_mb(proc.pid)
        c1 = cpu_seconds(proc.pid)
        w1 = time.monotonic()
        wait_until(w1, 10)
        c2 = cpu_seconds(proc.pid)
        res["idle_cpu_s_per_10s"] = round(c2 - c1, 3) if c1 is not None and c2 is not None else None
        res["cpu_total_at_20s"] = c2
        if mode != "empty":
            # 操作の開始を待つ
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline and not any("activity_start" in l for l in read_stats(log)):
                time.sleep(0.05)
            a_cpu0, a_t0 = cpu_seconds(proc.pid), time.monotonic()
            deadline = time.monotonic() + ACTIVITY_TIMEOUT
            while time.monotonic() < deadline and not any("activity_end" in l for l in read_stats(log)):
                time.sleep(0.1)
            a_cpu1, a_t1 = cpu_seconds(proc.pid), time.monotonic()
            if a_cpu0 is not None and a_cpu1 is not None:
                res["activity_wall_s"] = round(a_t1 - a_t0, 2)
                res["activity_cpu_s"] = round(a_cpu1 - a_cpu0, 2)
                res["activity_cpu_pct_of_core"] = round((a_cpu1 - a_cpu0) * 100 / (a_t1 - a_t0), 1)
            time.sleep(3)
            res["footprint_after_mb"] = footprint_mb(proc.pid)
            c3 = cpu_seconds(proc.pid)
            time.sleep(10)
            c4 = cpu_seconds(proc.pid)
            res["idle_cpu_after_s_per_10s"] = round(c4 - c3, 3) if c3 is not None and c4 is not None else None
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
    res["exit_code"] = proc.returncode
    res["stats"] = [parse_kv(l.removeprefix("TERACLAW_STAT ")) | {"_kind": l.split()[1]} for l in read_stats(log)]
    return res


def first_frame_runs(mode: str, n: int, extra_env: dict[str, str]) -> list[float]:
    """起動して最初のフレームまでの時間（ミリ秒、起動の直前から）を n 回測る。"""
    vals: list[float] = []
    for _ in range(n):
        env = dict(os.environ)
        env.update({"TERACLAW_MEASURE": "1", "TERACLAW_START_SECS": "999", "TERACLAW_QUIT_SECS": "2.5"})
        env.update(extra_env)
        env["TERACLAW_LAUNCH_NS"] = str(time.time_ns())
        out = subprocess.run([str(BIN), "measure", mode], capture_output=True, text=True, env=env, timeout=30)
        for line in out.stderr.splitlines():
            if line.startswith("TERACLAW_STAT first_frame"):
                v = parse_kv(line).get("since_launch_ms")
                if v and v != "NA":
                    vals.append(float(v))
        time.sleep(0.5)
    return vals


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("modes", nargs="*", default=["empty", "list", "stream", "editor"])
    ap.add_argument("--out", default=str(ROOT / "docs" / "s0" / "gpui" / "results.json"))
    ap.add_argument("--workdir", default=os.environ.get("TMPDIR", "/tmp"))
    ap.add_argument("--env", action="append", default=[], help="KEY=VALUE をアプリに渡す（複数可）")
    ap.add_argument("--first-frame", type=int, default=5, help="初回描画を測る起動の回数（0 で省く）")
    args = ap.parse_args()
    if not BIN.exists():
        print(f"{BIN} が無い。先に cargo build -p teraclaw-app --release", file=sys.stderr)
        return 1
    extra = dict(e.split("=", 1) for e in args.env)
    workdir = Path(args.workdir)
    workdir.mkdir(parents=True, exist_ok=True)
    out = Path(args.out)
    results = json.loads(out.read_text()) if out.exists() else {}
    for mode in args.modes:
        key = mode + ("" if not extra else "+" + ",".join(f"{k}={v}" for k, v in extra.items()))
        print(f"== {key}", file=sys.stderr, flush=True)
        r = run_mode(mode, workdir, extra)
        if args.first_frame > 0:
            ff = sorted(first_frame_runs(mode, args.first_frame, extra))
            r["first_frame_ms_runs"] = ff
            if ff:
                r["first_frame_ms_median"] = ff[len(ff) // 2]
                r["first_frame_ms_max"] = ff[-1]
        r["binary_bytes"] = BIN.stat().st_size
        r["measured_at"] = time.strftime("%Y-%m-%d %H:%M:%S %z")
        results[key] = r
        print(json.dumps(r, ensure_ascii=False, indent=1), file=sys.stderr, flush=True)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(results, ensure_ascii=False, indent=1) + "\n")
        time.sleep(2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
