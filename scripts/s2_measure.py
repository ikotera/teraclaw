#!/usr/bin/env python3
"""S2: 横断管理の画面（引数なしの teraclaw）を、デモのデータ（3 プロジェクト×1,000 件）で計測する。

    cargo build -p teraclaw-app --release -j 4
    python3 scripts/s2_measure.py bg [--first-frame 5]   # 窓を前面に出さない（利用者の作業を妨げない）
    python3 scripts/s2_measure.py fg                      # 窓を前面に出す（60 fps の再計測。短く終える）

bg: t=10s の Physical footprint、t=10〜20s の無操作時の CPU（窓は裏）、t=22s から自動スクロール 8 秒
    （フレームの間隔と 1 フレームの CPU の仕事）、その後の footprint。続けて初回描画を n 回。
fg: 起動時に窓を前面に出し（アプリ自身が activate する。合成イベントは送らない）、3 秒後から
    10 秒の無操作時の CPU（前面）、続けて 6 秒の自動スクロール。前面にできたかを lsappinfo で記録し、
    すぐ終了させる。
設定フォルダは毎回新しい一時フォルダ（利用者の ~/.config/teraclaw は使わない）。gateway には繋がない。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release" / "teraclaw"


def cpu_seconds(pid: int) -> float | None:
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True)
    s = out.stdout.strip()
    if not s:
        return None
    total = 0.0
    for p in s.split(":"):
        total = total * 60 + float(p)
    return total


def footprint_mb(pid: int) -> dict[str, float | None]:
    out = subprocess.run(["vmmap", "--summary", str(pid)], capture_output=True, text=True)
    res: dict[str, float | None] = {"now": None, "peak": None}
    for line in out.stdout.splitlines():
        m = re.match(r"Physical footprint( \(peak\))?:\s+([\d.]+)([KMG])", line.strip())
        if m:
            val = float(m.group(2)) * {"K": 1 / 1024, "M": 1.0, "G": 1024.0}[m.group(3)]
            res["peak" if m.group(1) else "now"] = round(val, 1)
    return res


def front_app() -> str:
    asn = subprocess.run(["lsappinfo", "front"], capture_output=True, text=True).stdout.strip()
    if not asn:
        return ""
    info = subprocess.run(["lsappinfo", "info", "-only", "name", asn], capture_output=True, text=True)
    return info.stdout.strip()


def load_avg() -> str:
    return subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout.strip()


def stats(log: Path) -> list[dict[str, str]]:
    out = []
    try:
        for line in log.read_text(errors="replace").splitlines():
            if line.startswith("TERACLAW_STAT"):
                parts = line.split()
                d = dict(kv.split("=", 1) for kv in parts[2:] if "=" in kv)
                d["_kind"] = parts[1] if len(parts) > 1 else ""
                out.append(d)
    except FileNotFoundError:
        pass
    return out


def wait_stat(log: Path, kind: str, timeout: float) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if any(s["_kind"] == kind for s in stats(log)):
            return True
        time.sleep(0.1)
    return False


def launch(env_extra: dict[str, str], log: Path, cfg: Path) -> subprocess.Popen:
    env = dict(os.environ)
    env.pop("TERACLAW_ZEROCLAW_TOKEN", None)
    env.update(
        {
            "TERACLAW_DEMO": "1",
            "TERACLAW_CONFIG_DIR": str(cfg),
            "TERACLAW_MEASURE": "1",
            "TERACLAW_LAUNCH_NS": str(time.time_ns()),
        }
    )
    env.update(env_extra)
    env.update(EXTRA)
    f = log.open("w")
    return subprocess.Popen([str(BIN)], stdout=f, stderr=subprocess.STDOUT, env=env)


def stop(proc: subprocess.Popen) -> None:
    if proc.poll() is None:
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


EXTRA: dict[str, str] = {}


def run_bg(work: Path) -> dict:
    cfg = work / "cfg-bg"
    log = work / "bg.log"
    res: dict = {"load_before": load_avg()}
    t0 = time.monotonic()
    proc = launch(
        {"TERACLAW_BACKGROUND": "1", "TERACLAW_UI_AUTOSCROLL": "22", "TERACLAW_RUN_SECS": "8", "TERACLAW_QUIT_SECS": "120"},
        log,
        cfg,
    )
    try:
        time.sleep(max(0.0, t0 + 10 - time.monotonic()))
        res["footprint_10s_mb"] = footprint_mb(proc.pid)
        c1 = cpu_seconds(proc.pid)
        time.sleep(10)
        c2 = cpu_seconds(proc.pid)
        res["idle_cpu_s_per_10s_background"] = round(c2 - c1, 3) if c1 is not None and c2 is not None else None
        res["front_app_during_idle"] = front_app()
        wait_stat(log, "autoscroll_start", 20)
        a0, w0 = cpu_seconds(proc.pid), time.monotonic()
        wait_stat(log, "activity_end", 30)
        a1, w1 = cpu_seconds(proc.pid), time.monotonic()
        if a0 is not None and a1 is not None:
            res["scroll_cpu_pct_of_core"] = round((a1 - a0) * 100 / (w1 - w0), 1)
        time.sleep(3)
        res["footprint_after_scroll_mb"] = footprint_mb(proc.pid)
        c3 = cpu_seconds(proc.pid)
        time.sleep(10)
        c4 = cpu_seconds(proc.pid)
        res["idle_cpu_after_scroll_s_per_10s"] = round(c4 - c3, 3) if c3 is not None and c4 is not None else None
    finally:
        stop(proc)
    res["exit_code"] = proc.returncode
    res["stats"] = stats(log)
    res["saved_ui_state"] = (cfg / "ui-state.json").exists()
    res["load_after"] = load_avg()
    return res


def first_frames(work: Path, n: int) -> list[float]:
    vals = []
    for i in range(n):
        log = work / f"ff{i}.log"
        proc = launch({"TERACLAW_BACKGROUND": "1", "TERACLAW_QUIT_SECS": "3"}, log, work / f"cfg-ff{i}")
        try:
            proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            stop(proc)
        for s in stats(log):
            if s["_kind"] == "first_frame" and s.get("since_launch_ms", "NA") != "NA":
                vals.append(float(s["since_launch_ms"]))
        time.sleep(0.5)
    return sorted(vals)


def run_fg(work: Path) -> dict:
    cfg = work / "cfg-fg"
    log = work / "fg.log"
    res: dict = {"load_before": load_avg()}
    t0 = time.monotonic()
    # 起動 → 3 秒待つ → 10 秒の無操作（前面）→ t=14 から 6 秒の自動スクロール → 終了
    proc = launch(
        {"TERACLAW_UI_AUTOSCROLL": "14", "TERACLAW_RUN_SECS": "6", "TERACLAW_QUIT_SECS": "24"},
        log,
        cfg,
    )
    try:
        time.sleep(max(0.0, t0 + 3 - time.monotonic()))
        res["front_app_at_3s"] = front_app()
        c1 = cpu_seconds(proc.pid)
        time.sleep(10)
        c2 = cpu_seconds(proc.pid)
        res["idle_cpu_s_per_10s_foreground"] = round(c2 - c1, 3) if c1 is not None and c2 is not None else None
        res["front_app_at_13s"] = front_app()
        res["footprint_13s_mb"] = footprint_mb(proc.pid)
        wait_stat(log, "autoscroll_start", 10)
        a0, w0 = cpu_seconds(proc.pid), time.monotonic()
        wait_stat(log, "activity_end", 15)
        a1, w1 = cpu_seconds(proc.pid), time.monotonic()
        res["front_app_after_scroll"] = front_app()
        if a0 is not None and a1 is not None:
            res["scroll_cpu_pct_of_core"] = round((a1 - a0) * 100 / (w1 - w0), 1)
        res["footprint_after_scroll_mb"] = footprint_mb(proc.pid)
    finally:
        stop(proc)
    res["exit_code"] = proc.returncode
    res["stats"] = stats(log)
    res["load_after"] = load_avg()
    return res


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["bg", "fg"])
    ap.add_argument("--first-frame", type=int, default=5)
    ap.add_argument("--env", action="append", default=[], help="KEY=VALUE をアプリに渡す（複数可）")
    ap.add_argument("--out", default=str(ROOT / "docs" / "steps" / "S2" / "measure.json"))
    args = ap.parse_args()
    if not BIN.exists():
        print(f"{BIN} が無い。先に cargo build -p teraclaw-app --release -j 4", file=sys.stderr)
        return 1
    EXTRA.update(dict(e.split("=", 1) for e in args.env))
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s2-"))
    try:
        if args.mode == "bg":
            r = run_bg(work)
            if args.first_frame > 0:
                ff = first_frames(work, args.first_frame)
                r["first_frame_ms_runs"] = ff
                if ff:
                    r["first_frame_ms_median"] = ff[len(ff) // 2]
                    r["first_frame_ms_max"] = ff[-1]
        else:
            r = run_fg(work)
        r["binary_bytes"] = BIN.stat().st_size
        r["measured_at"] = time.strftime("%Y-%m-%d %H:%M:%S %z")
        r["env"] = EXTRA
    finally:
        shutil.rmtree(work, ignore_errors=True)
    out = Path(args.out)
    results = json.loads(out.read_text()) if out.exists() else {}
    key = args.mode + ("" if not EXTRA else "+" + ",".join(f"{k}={v}" for k, v in EXTRA.items()))
    base = key
    n = 1
    while key in results:
        n += 1
        key = f"{base}#{n}"
    results[key] = r
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(results, ensure_ascii=False, indent=1) + "\n")
    print(json.dumps(r, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
