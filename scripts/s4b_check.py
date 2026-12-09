#!/usr/bin/env python3
"""S4b: F の Git・D の差分のタブ・塊の取り消し・ファイルの監視の確認、画面の撮影、計測。

    cargo build -p teraclaw-app --release -j 4
    python3 -I scripts/s4b_check.py flows            # 一時フォルダの試験用リポジトリでアプリを動かし、ディスクの結果を確かめる
    python3 -I scripts/s4b_check.py shots <出力先>    # 代表の画面を撮る（窓だけ）
    python3 -I scripts/s4b_check.py measure          # メモリ・無操作時の CPU・git status の時間（裏の窓）

S4a の s4a_check.py と同じ方式: 操作はアプリの中のタイマーと環境変数（app/settings.rs の一覧）で
再生し、キーボード・マウスの合成イベントは送らない。試験用のリポジトリは一時フォルダに `git init` で作り、
user.name・user.email はその場で渡す（git のグローバルの設定は読まない・変えない）。設定フォルダも
一時フォルダ。gateway には繋がない（TERACLAW_DEMO=1）。実際のリポジトリ（~/Github/zeroclaw）は
measure で読むだけ（塊の取り消しは走らせない）。起動したプロセスは PID を指定して必ず終了させる。
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from list_windows import windows  # noqa: E402
from s2_measure import cpu_seconds, footprint_mb, load_avg, stats  # noqa: E402

ROOT = HERE.parent
BIN = ROOT / "target" / "release" / "teraclaw"

GIT_ENV = {
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_TERMINAL_PROMPT": "0",
}


def git(repo: Path, *args: str) -> str:
    env = {**os.environ, **GIT_ENV}
    out = subprocess.run(
        ["git", "-c", "user.name=teraclaw test", "-c", "user.email=test@example.invalid",
         "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-C", str(repo), *args],
        env=env, capture_output=True, text=True,
    )
    if out.returncode != 0:
        raise RuntimeError(f"git {args}: {out.stderr}")
    return out.stdout


NOTES_BASE = "".join(f"line {i}\n" for i in range(1, 41))
# 塊 1: 5 行目の変更、塊 2: 30 行目の後に 1 行足す
NOTES_WORK = NOTES_BASE.replace("line 5\n", "LINE 5 (changed by the agent)\n").replace(
    "line 30\n", "line 30\nadded by the agent\n")
# 塊 2 だけを戻した内容
NOTES_HUNK2_REVERTED = NOTES_BASE.replace("line 5\n", "LINE 5 (changed by the agent)\n")


def make_repo(work: Path, name: str = "repo") -> Path:
    """試験用のリポジトリ: コミットの後に、変更・名前の変更・削除・未追跡（日本語と空白）を作る。"""
    repo = work / name
    repo.mkdir(parents=True)
    git(repo, "init", "-q")
    (repo / "notes.txt").write_text(NOTES_BASE)
    (repo / "src").mkdir()
    (repo / "src" / "app.rs").write_text("".join(f"fn f{i}() -> i32 {{ {i} }}\n" for i in range(30)))
    jp = repo / "日本語 フォルダ"
    jp.mkdir()
    (jp / "メモ.md").write_text("# メモ\n\n最初の行。\n")
    (repo / "old name.txt").write_text("rename me\n")
    (repo / "remove.txt").write_text("remove me\n")
    (repo / "deep" / "a" / "b").mkdir(parents=True)
    (repo / "deep" / "a" / "b" / "quiet.txt").write_text("quiet\n")
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "first")
    (repo / "notes.txt").write_text(NOTES_WORK)
    (repo / "src" / "app.rs").write_text((repo / "src" / "app.rs").read_text().replace("{ 7 }", "{ 70 }"))
    (jp / "メモ.md").write_text("# メモ\n\n最初の行。\nエージェントが足した行。\n")
    git(repo, "mv", "old name.txt", "new name.txt")
    (repo / "remove.txt").unlink()
    (repo / "new file.txt").write_text("untracked\n")
    (jp / "新規.md").write_text("新しいファイル\n")
    return repo


EXPECTED_ENTRIES = 7  # notes.txt, src/app.rs, メモ.md, new name.txt(R), remove.txt(D), new file.txt(?), 新規.md(?)


def launch(env_extra: dict[str, str], log: Path, cfg: Path) -> subprocess.Popen:
    env = dict(os.environ)
    env.pop("TERACLAW_ZEROCLAW_TOKEN", None)
    env.update({
        "TERACLAW_DEMO": "1",
        "TERACLAW_BACKGROUND": "1",
        "TERACLAW_CONFIG_DIR": str(cfg),
        "TERACLAW_EDITOR_LOG": "1",
        "TERACLAW_GIT_LOG": "1",
        "TERACLAW_UI_RESTORE_TABS": "0",
        "TERACLAW_UI_RESTORE_FILES": "0",
        "TERACLAW_QUIT_SECS": "30",
        # 試験の git はグローバルの設定を読まない（アプリが呼ぶ git にも効く）
        **GIT_ENV,
    })
    env.update(env_extra)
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


def wait_for(log: Path, needle: str, timeout: float, after: int = 0) -> bool:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if log.exists() and needle in log.read_text(errors="replace")[after:]:
            return True
        time.sleep(0.05)
    return False


def history(cfg: Path) -> list[dict]:
    idx = cfg / "history" / "index.jsonl"
    if not idx.exists():
        return []
    return [json.loads(line) for line in idx.read_text().splitlines() if line.strip()]


def run(name: str, work: Path, env: dict[str, str], secs: float, during=None) -> tuple[Path, Path, list[dict], dict]:
    cfg = work / f"cfg-{name}"
    log = work / f"{name}.log"
    proc = launch(env, log, cfg)
    extra: dict = {}
    try:
        if during:
            extra = during(log) or {}
        end = time.monotonic() + secs
        while time.monotonic() < end and proc.poll() is None:
            time.sleep(0.1)
    finally:
        stop(proc)
    return cfg, log, stats(log), extra


def kinds(st: list[dict], kind: str) -> list[dict]:
    return [s for s in st if s["_kind"] == kind]


def flows() -> dict:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4b-flows-"))
    res: dict = {"work": str(work), "load_avg": load_avg()}
    try:
        # A: 変更の一覧 → 差分のタブ → 塊 2 だけ取り消し → ディスクはその塊だけ戻る → ⌘Z 相当で元に戻る
        repo = make_repo(work, "repo-a")
        notes = repo / "notes.txt"

        def during_a(log: Path) -> dict:
            got = {}
            if wait_for(log, "hunk_revert result=", 15):
                time.sleep(0.2)
                got["after_revert"] = notes.read_text()
            if wait_for(log, "hunk_undo result=", 15):
                time.sleep(0.2)
                got["after_undo"] = notes.read_text()
            return got

        cfg, log, st, got = run("revert_undo", work, {
            "TERACLAW_UI_FILES_OPEN": str(repo),
            "TERACLAW_UI_FILES_MODE": "git",
            "TERACLAW_UI_DIFF_OPEN": "notes.txt",
            "TERACLAW_UI_DIFF_REVERT": "1",
            "TERACLAW_UI_DIFF_REVERT_AFTER": "4",
            "TERACLAW_UI_DIFF_UNDO_AFTER": "7",
            "TERACLAW_QUIT_SECS": "12",
        }, 12, during_a)
        first = kinds(st, "git_status")[:1]
        recs = history(cfg)
        res["A_revert_undo"] = {
            "status_entries": first[0].get("entries") if first else None,
            "status_ok": bool(first) and first[0].get("entries") == str(EXPECTED_ENTRIES),
            "diff_open": kinds(st, "diff_open")[:1],
            "two_hunks": any(s.get("hunks") == "2" for s in kinds(st, "diff_open")),
            "revert": kinds(st, "hunk_revert"),
            "only_hunk2_reverted": got.get("after_revert") == NOTES_HUNK2_REVERTED,
            "undo": kinds(st, "hunk_undo"),
            "undo_restored": got.get("after_undo") == NOTES_WORK,
            "final_on_disk_is_work": notes.read_text() == NOTES_WORK,
            "history_kinds": [r["kind"] for r in recs],
            "history_ok": [r["kind"] for r in recs] == ["revert_hunk", "revert"],
            "git_refreshed_after_write": any(s.get("reason") in ("write", "watch") for s in kinds(st, "git_status")),
            "no_tmp_left": not any(p.name.endswith(".tmp") for p in repo.rglob("*")),
            "repo_head_unchanged": git(repo, "rev-list", "--count", "HEAD").strip() == "1",
        }

        # B: エディタで同じファイルに保存していない変更があると取り消さない
        repo = make_repo(work, "repo-b")
        cfg, log, st, _ = run("dirty_refused", work, {
            "TERACLAW_UI_FILES_OPEN": str(repo),
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_CURSOR": "1:1",
            "TERACLAW_UI_EDITOR_INSERT": "unsaved edit\\n",
            "TERACLAW_UI_DIFF_OPEN": "notes.txt",
            "TERACLAW_UI_DIFF_OPEN_AFTER": "3",
            "TERACLAW_UI_DIFF_REVERT": "0",
            "TERACLAW_UI_DIFF_REVERT_AFTER": "7",
            "TERACLAW_QUIT_SECS": "14",
        }, 14)
        res["B_dirty_refused"] = {
            "revert": kinds(st, "hunk_revert"),
            "refused": any(s.get("result") == "dirty" for s in kinds(st, "hunk_revert")),
            "disk_unchanged": (repo / "notes.txt").read_text() == NOTES_WORK,
            "no_history": history(cfg) == [],
        }

        # C: 差分を出した後に外で書き換わったら、書かずに衝突（監視を切って競合を作る）
        repo = make_repo(work, "repo-c")
        external = NOTES_WORK + "written by another agent\n"

        def during_c(log: Path) -> dict:
            if wait_for(log, "diff_open result=ok", 10):
                time.sleep(0.3)
                (repo / "notes.txt").write_text(external)
            return {}

        cfg, log, st, _ = run("conflict", work, {
            "TERACLAW_UI_FILES_OPEN": str(repo),
            "TERACLAW_GIT_WATCH": "0",
            "TERACLAW_UI_DIFF_OPEN": "notes.txt",
            "TERACLAW_UI_DIFF_REVERT": "0",
            "TERACLAW_UI_DIFF_REVERT_AFTER": "4",
            "TERACLAW_QUIT_SECS": "6",
        }, 6, during_c)
        res["C_conflict"] = {
            "revert": kinds(st, "hunk_revert"),
            "conflict": any(s.get("result") == "conflict" for s in kinds(st, "hunk_revert")),
            "disk_is_external": (repo / "notes.txt").read_text() == external,
            "no_history": history(cfg) == [],
        }

        # D: 監視: 外からの変更が一覧・開いているファイルに反映される
        repo = make_repo(work, "repo-d")

        def during_d(log: Path) -> dict:
            got: dict = {}
            if not wait_for(log, "git_status reason=open", 10):
                return got
            wait_for(log, "watch_plan", 5)
            time.sleep(1.0)
            # (1) ルートに新しいファイル（ルートは監視している）
            mark = len(log.read_text(errors="replace"))
            t0 = time.monotonic()
            (repo / "agent-new.txt").write_text("new\n")
            ok = wait_for(log, f"entries={EXPECTED_ENTRIES + 1}", 5, mark)
            got["new_file_seen"] = ok
            got["new_file_latency_s"] = round(time.monotonic() - t0, 2) if ok else None
            time.sleep(1.5)
            # (2) 開いている（未編集の）ファイルを書き換え → エディタが読み直す
            mark = len(log.read_text(errors="replace"))
            t0 = time.monotonic()
            (repo / "src" / "app.rs").write_text("fn main() {}\n")
            ok = wait_for(log, "editor_reload", 5, mark)
            got["open_file_reloaded"] = ok
            got["open_file_latency_s"] = round(time.monotonic() - t0, 2) if ok else None
            # (3) 展開していない・変更の無いフォルダの中の変更（監視の外。拾わないのが仕様。
            #     前の出来事の遅らせた取り直しが済むまで待ってから書く）
            time.sleep(7)
            mark = len(log.read_text(errors="replace"))
            (repo / "deep" / "a" / "b" / "quiet.txt").write_text("changed quietly\n")
            got["unwatched_dir_not_seen_in_4s"] = not wait_for(log, "git_status", 4, mark)
            # (4) .git の変化（ステージ）→ 取り直し（試験用のリポジトリへの git add）
            mark = len(log.read_text(errors="replace"))
            git(repo, "add", "agent-new.txt")
            got["git_index_change_seen"] = wait_for(log, "git_status reason=watch", 5, mark)
            return got

        cfg, log, st, got = run("watch", work, {
            "TERACLAW_UI_FILES_OPEN": str(repo),
            "TERACLAW_UI_FILES_MODE": "git",
            "TERACLAW_UI_EDITOR_OPEN": "src/app.rs",
            "TERACLAW_QUIT_SECS": "30",
        }, 0.5, during_d)
        res["D_watch"] = {
            **got,
            "watch_plan": kinds(st, "watch_plan")[-1:],
            "batches": len(kinds(st, "watch_batch")),
            "git_status_runs": len(kinds(st, "git_status")),
        }

        # E: リポジトリでないフォルダ・未追跡のファイルの差分（取り消せない）
        plain = work / "plain-folder"
        plain.mkdir()
        (plain / "a.txt").write_text("a\n")
        cfg, log, st, _ = run("not_repo", work, {
            "TERACLAW_UI_FILES_OPEN": str(plain),
            "TERACLAW_UI_FILES_MODE": "git",
            "TERACLAW_QUIT_SECS": "8",
        }, 8)
        res["E_not_repo"] = {
            "status": kinds(st, "git_status")[:1],
            "detected_not_repo": any(s.get("repo") == "false" for s in kinds(st, "git_status")),
        }
        repo = make_repo(work, "repo-f")
        cfg, log, st, _ = run("untracked", work, {
            "TERACLAW_UI_FILES_OPEN": str(repo),
            "TERACLAW_UI_DIFF_OPEN": "new file.txt",
            "TERACLAW_UI_DIFF_REVERT": "0",
            "TERACLAW_UI_DIFF_REVERT_AFTER": "4",
            "TERACLAW_QUIT_SECS": "8",
        }, 8)
        res["F_untracked"] = {
            "diff_open": kinds(st, "diff_open")[:1],
            "revert": kinds(st, "hunk_revert"),
            "blocked": any(s.get("result") == "blocked" for s in kinds(st, "hunk_revert")) or
                       any(s.get("result") == "error" for s in kinds(st, "hunk_revert")),
            "not_reverted": (repo / "new file.txt").read_text() == "untracked\n",
        }
        checks = []
        for k, d in res.items():
            if not isinstance(d, dict):
                continue
            for kk, v in d.items():
                if isinstance(v, bool):
                    checks.append((f"{k}.{kk}", v))
        res["checks_failed"] = [k for k, ok in checks if not ok]
        res["all_ok"] = not res["checks_failed"]
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return res


def shot(out: Path, env: dict[str, str], wait: float, cfg: Path, during=None) -> str:
    log = cfg.parent / f"{out.stem}.log"
    proc = launch({**env, "TERACLAW_QUIT_SECS": "60"}, log, cfg)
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
            return "window not found"
        if during:
            during(log)
        time.sleep(wait)
        subprocess.run(["screencapture", "-o", "-x", "-l", str(wid), str(out)], check=True)
        return f"{out} (window {wid})"
    finally:
        stop(proc)


def shots(dest: Path) -> dict:
    dest.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4b-shots-"))
    res: dict = {}
    try:
        common = {
            "TERACLAW_UI_FILES_MODE": "git",
            "TERACLAW_UI_LAYOUT": "left=230,chat=300,right=280,editor=0.74",
            "TERACLAW_UI_WINDOW": "1440x900",
        }
        repo = make_repo(work, "repo-light")
        res["light_confirm"] = shot(dest / "s4b-light-git-diff-confirm.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(repo), "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_DIFF_OPEN": "notes.txt", "TERACLAW_UI_DIFF_ASK": "1", "TERACLAW_UI_DIFF_ASK_AFTER": "2.5",
        }, 4, work / "cfg-1")
        repo = make_repo(work, "repo-dark")
        res["dark_reverted"] = shot(dest / "s4b-dark-reverted.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(repo), "TERACLAW_UI_APPEARANCE": "dark",
            "TERACLAW_UI_DIFF_OPEN": "notes.txt",
            "TERACLAW_UI_DIFF_REVERT": "0", "TERACLAW_UI_DIFF_REVERT_AFTER": "2.5",
        }, 4.5, work / "cfg-2")
        repo = make_repo(work, "repo-split")
        res["dark_split"] = shot(dest / "s4b-dark-split-japanese.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(repo), "TERACLAW_UI_APPEARANCE": "dark",
            "TERACLAW_UI_DIFF_OPEN": "日本語 フォルダ/メモ.md", "TERACLAW_UI_DIFF_SPLIT": "1",
        }, 4, work / "cfg-3")
        repo = make_repo(work, "repo-narrow")
        res["narrow"] = shot(dest / "s4b-narrow-820x560.png", {
            "TERACLAW_UI_FILES_MODE": "git", "TERACLAW_UI_WINDOW": "820x560",
            "TERACLAW_UI_FILES_OPEN": str(repo), "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_DIFF_OPEN": "new file.txt",
        }, 4, work / "cfg-4")
        plain = work / "plain"
        plain.mkdir()
        res["not_repo"] = shot(dest / "s4b-light-not-a-repo.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(plain), "TERACLAW_UI_APPEARANCE": "light",
        }, 3, work / "cfg-5")
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return res


def make_big_repo(work: Path, files: int = 600, changed: int = 300, untracked: int = 100) -> Path:
    repo = work / "big-repo"
    (repo / "src").mkdir(parents=True)
    git(repo, "init", "-q")
    for i in range(files):
        (repo / "src" / f"m{i:04}.rs").write_text("".join(f"fn f{j}() -> u32 {{ {j} }}\n" for j in range(60)))
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "first")
    for i in range(changed):
        p = repo / "src" / f"m{i:04}.rs"
        p.write_text(p.read_text().replace("{ 3 }", "{ 30 }").replace("{ 40 }", "{ 400 }"))
    for i in range(untracked):
        (repo / f"new{i:03}.txt").write_text("x\n")
    return repo


def git_status_time(repo: Path, runs: int = 5) -> list[float]:
    """アプリと同じ引数の git status の時間（秒）。読み取りだけ（--no-optional-locks）。"""
    out = []
    for _ in range(runs):
        t0 = time.monotonic()
        subprocess.run(["git", "--no-optional-locks", "--literal-pathspecs", "-c", "core.fsmonitor=false",
                        "-C", str(repo), "status", "--porcelain=v2", "-z", "--branch",
                        "--untracked-files=all", "--renames", "--ignore-submodules=dirty"],
                       capture_output=True, env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"})
        out.append(round(time.monotonic() - t0, 3))
    return out


def measure() -> dict:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4b-measure-"))
    res: dict = {"binary_bytes": BIN.stat().st_size, "load_avg": load_avg()}
    try:
        big = make_big_repo(work)
        zeroclaw = Path.home() / "Github" / "zeroclaw"
        res["big_repo_git_status_s"] = git_status_time(big)
        if zeroclaw.is_dir():
            res["zeroclaw_tracked_files"] = len(subprocess.run(
                ["git", "-C", str(zeroclaw), "ls-files", "-z"], capture_output=True).stdout.split(b"\0")) - 1
            res["zeroclaw_git_status_s"] = git_status_time(zeroclaw)
        # S4a と同じ構成（一覧 3,000 件＋チャットのタブ 3＋フォルダ 3＋エディタのタブ）＋ Git の一覧（変更 400 件）＋差分のタブ
        folders = [str(big), str(ROOT)] + ([str(zeroclaw)] if zeroclaw.is_dir() else [])
        env = {
            "TERACLAW_UI_OPEN": "0,1,2",
            "TERACLAW_UI_ACTIVE_TAB": "0",
            "TERACLAW_UI_FILES_OPEN": ",".join(folders),
            "TERACLAW_UI_FILES_ACTIVE": "0",
            "TERACLAW_UI_FILES_MODE": "git",
            "TERACLAW_UI_EDITOR_OPEN": ",".join(str(big / "src" / f"m{i:04}.rs") for i in range(4)),
            "TERACLAW_UI_DIFF_OPEN": "src/m0000.rs",
            "TERACLAW_QUIT_SECS": "60",
        }
        cfg, log = work / "cfg-mem", work / "mem.log"
        proc = launch(env, log, cfg)
        try:
            time.sleep(10)
            res["footprint_t10"] = footprint_mb(proc.pid)
            a = cpu_seconds(proc.pid)
            time.sleep(10)
            b = cpu_seconds(proc.pid)
            res["idle_cpu_10s_bg_with_watch"] = None if a is None or b is None else round(b - a, 3)
            res["footprint_t20"] = footprint_mb(proc.pid)
        finally:
            stop(proc)
        st = stats(log)
        res["app_git_status"] = [s for s in st if s["_kind"] == "git_status"][:6]
        res["app_watch_plan"] = [s for s in st if s["_kind"] == "watch_plan"][-1:]
        res["app_diff_open"] = [s for s in st if s["_kind"] == "diff_open"][:2]
        # 比較: 監視なし
        cfg, log = work / "cfg-nowatch", work / "nowatch.log"
        proc = launch({**env, "TERACLAW_GIT_WATCH": "0"}, log, cfg)
        try:
            time.sleep(10)
            a = cpu_seconds(proc.pid)
            time.sleep(10)
            b = cpu_seconds(proc.pid)
            res["idle_cpu_10s_bg_no_watch"] = None if a is None or b is None else round(b - a, 3)
            res["footprint_no_watch_t20"] = footprint_mb(proc.pid)
        finally:
            stop(proc)
        # zeroclaw だけを Git の表示で開いた（数千ファイルのリポジトリ。読むだけ）
        if zeroclaw.is_dir():
            cfg, log = work / "cfg-zc", work / "zc.log"
            proc = launch({"TERACLAW_UI_FILES_OPEN": str(zeroclaw), "TERACLAW_UI_FILES_MODE": "git",
                           "TERACLAW_QUIT_SECS": "20"}, log, cfg)
            try:
                time.sleep(8)
                a = cpu_seconds(proc.pid)
                time.sleep(10)
                b = cpu_seconds(proc.pid)
                res["zeroclaw_idle_cpu_10s_bg"] = None if a is None or b is None else round(b - a, 3)
            finally:
                stop(proc)
            res["zeroclaw_app_git_status"] = [s for s in stats(log) if s["_kind"] == "git_status"][:3]
            res["zeroclaw_watch_plan"] = [s for s in stats(log) if s["_kind"] == "watch_plan"][-1:]
    finally:
        shutil.rmtree(work, ignore_errors=True)
    res["load_avg_end"] = load_avg()
    return res


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "flows"
    if mode == "flows":
        res = flows()
    elif mode == "shots":
        res = shots(Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "docs" / "steps" / "S4b")
    elif mode == "measure":
        res = measure()
    else:
        print(__doc__, file=sys.stderr)
        return 2
    print(json.dumps(res, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
