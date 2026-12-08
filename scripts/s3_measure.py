#!/usr/bin/env python3
"""S3: 会話の画面（C チャット）を、デモのデータ（一覧 3,000 件＋500 メッセージの会話）で計測する。

    cargo build -p teraclaw-app --release -j 4
    python3 scripts/s3_measure.py bg     # 窓を前面に出さない
    python3 scripts/s3_measure.py fg     # 窓を前面に出す（2 回、各 10 秒以内）

bg:
  tabs    : タブ 3 つ（0 番目が 500 メッセージ）を開き、t=8s の footprint、t=8〜18s の無操作時の CPU（裏）、
            t=20s から会話を 8 秒自動スクロール（フレームの間隔）、その後の footprint と 10 秒の無操作時の CPU
  waiting : 新しい会話で依頼を送り、承認カードで止めた状態（実行中・出来事なし）の 10 秒の CPU
  stream  : 承認を自動で通し、逐次の chunk（既定 300 字/秒）が流れている 5 秒の CPU
  first   : 500 メッセージの会話を開いた状態での初回描画（3 回）
fg（前面。アプリ自身が activate する。合成イベントは送らない）:
  s2      : タブなし（S2 と同じ画面）で t=2〜9s の無操作時の CPU
  tabs    : タブ 3 つで t=2〜7s の無操作時の CPU、t=7s から 3 秒の会話の自動スクロール
設定フォルダは毎回新しい一時フォルダ。gateway には繋がない。結果は JSON で標準出力に出す。
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from s2_measure import (  # noqa: E402
    BIN,
    cpu_seconds,
    footprint_mb,
    front_app,
    launch,
    load_avg,
    stats,
    stop,
)

TABS = {"TERACLAW_UI_OPEN": "0,1,2", "TERACLAW_UI_ACTIVE_TAB": "0"}


def wait_line(log: Path, needle: str, timeout: float) -> float | None:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if log.exists() and needle in log.read_text(errors="replace"):
            return time.monotonic()
        time.sleep(0.05)
    return None


def cpu_window(pid: int, secs: float) -> float | None:
    a = cpu_seconds(pid)
    time.sleep(secs)
    b = cpu_seconds(pid)
    if a is None or b is None:
        return None
    return round(b - a, 3)


def frames(log: Path, mode: str) -> dict | None:
    for s in stats(log):
        if s.get("_kind") == "frames" and s.get("mode") == mode:
            return s
    return None


def run_tabs_bg(work: Path) -> dict:
    log = work / "tabs.log"
    env = {"TERACLAW_BACKGROUND": "1", "TERACLAW_UI_CHAT_AUTOSCROLL": "20", "TERACLAW_QUIT_SECS": "60", **TABS}
    proc = launch(env, log, work / "cfg-tabs")
    try:
        time.sleep(8)
        fp1 = footprint_mb(proc.pid)
        idle = cpu_window(proc.pid, 10)
        time.sleep(2)
        scroll_cpu = cpu_window(proc.pid, 8.5)
        time.sleep(0.5)
        fp2 = footprint_mb(proc.pid)
        time.sleep(1)
        idle2 = cpu_window(proc.pid, 10)
    finally:
        stop(proc)
    return {
        "idle_cpu_10s_bg_after_scroll": idle2,
        "footprint_t8": fp1,
        "idle_cpu_10s_bg": idle,
        "chat_scroll_cpu_8_5s_bg": scroll_cpu,
        "chat_scroll_frames_bg": frames(log, "chat"),
        "footprint_after_scroll": fp2,
    }


def run_waiting(work: Path) -> dict:
    log = work / "waiting.log"
    env = {
        "TERACLAW_BACKGROUND": "1",
        "TERACLAW_QUIT_SECS": "60",
        "TERACLAW_LOG_FRAMES": "1",
        "TERACLAW_UI_NEW_CHAT": "1",
        "TERACLAW_UI_SEND": "measure: waiting for approval",
    }
    proc = launch(env, log, work / "cfg-wait")
    try:
        t = wait_line(log, "TERACLAW_FRAME approval_request", 20)
        time.sleep(1)
        cpu = cpu_window(proc.pid, 10) if t else None
        fp = footprint_mb(proc.pid)
    finally:
        stop(proc)
    return {"approval_seen": t is not None, "waiting_cpu_10s_bg": cpu, "footprint": fp}


def run_stream(work: Path) -> dict:
    log = work / "stream.log"
    env = {
        "TERACLAW_BACKGROUND": "1",
        "TERACLAW_QUIT_SECS": "60",
        "TERACLAW_LOG_FRAMES": "1",
        "TERACLAW_UI_NEW_CHAT": "1",
        "TERACLAW_UI_SEND": "measure: streaming",
        "TERACLAW_UI_AUTO_APPROVE": "approve",
    }
    proc = launch(env, log, work / "cfg-stream")
    try:
        t = wait_line(log, "TERACLAW_FRAME chunk", 30)
        time.sleep(0.5)
        cpu = cpu_window(proc.pid, 5) if t else None
        text = log.read_text(errors="replace")
        chunks = text.count("TERACLAW_FRAME chunk")
        done = "TERACLAW_FRAME done" in text
        fp = footprint_mb(proc.pid)
    finally:
        stop(proc)
    return {
        "stream_seen": t is not None,
        "stream_cpu_5s_bg": cpu,
        "stream_cpu_pct_of_one_core": None if cpu is None else round(cpu / 5 * 100, 1),
        "chunks_until_sample_end": chunks,
        "finished_within_sample": done,
        "footprint": fp,
    }


def run_first(work: Path, n: int) -> list[str]:
    out = []
    for i in range(n):
        log = work / f"first{i}.log"
        proc = launch({"TERACLAW_BACKGROUND": "1", "TERACLAW_QUIT_SECS": "4", **TABS}, log, work / f"cfg-f{i}")
        try:
            proc.wait(timeout=15)
        except Exception:  # noqa: BLE001
            pass
        finally:
            stop(proc)
        for s in stats(log):
            if s.get("_kind") == "first_frame":
                out.append(s.get("since_launch_ms", "NA"))
    return out


def run_fg(work: Path) -> dict:
    res: dict = {"load_avg_before": load_avg()}
    # 1 回目: S2 と同じ画面（タブなし）
    log = work / "fg-s2.log"
    proc = launch({"TERACLAW_QUIT_SECS": "10", "TERACLAW_UI_RESTORE_TABS": "0"}, log, work / "cfg-fg1")
    try:
        time.sleep(2)
        res["s2_front_app"] = front_app()
        res["s2_idle_cpu_7s_fg"] = cpu_window(proc.pid, 7)
        res["s2_front_app_end"] = front_app()
    finally:
        stop(proc)
    time.sleep(1)
    # 2 回目: タブ 3 つ
    log = work / "fg-tabs.log"
    env = {"TERACLAW_QUIT_SECS": "10", "TERACLAW_UI_CHAT_AUTOSCROLL": "7", "TERACLAW_RUN_SECS": "2.5", **TABS}
    proc = launch(env, log, work / "cfg-fg2")
    try:
        time.sleep(2)
        res["tabs_front_app"] = front_app()
        res["tabs_idle_cpu_5s_fg"] = cpu_window(proc.pid, 5)
        time.sleep(0.2)
        res["tabs_scroll_cpu_2_5s_fg"] = cpu_window(proc.pid, 2.5)
        time.sleep(0.8)
    finally:
        stop(proc)
    res["tabs_scroll_frames_fg"] = frames(log, "chat")
    return res


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "bg"
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s3-measure-"))
    res: dict = {"mode": mode, "binary_bytes": os.path.getsize(BIN), "load_avg": load_avg()}
    if mode == "bg":
        res["tabs"] = run_tabs_bg(work)
        res["waiting"] = run_waiting(work)
        res["stream"] = run_stream(work)
        res["first_frame_since_launch_ms"] = run_first(work, 3)
    else:
        res["fg"] = run_fg(work)
    res["load_avg_end"] = load_avg()
    print(json.dumps(res, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
