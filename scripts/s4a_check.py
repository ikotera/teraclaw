#!/usr/bin/env python3
"""S4a: F の Files と D のエディタの、保存の流れの確認・画面の撮影・計測。

    cargo build -p teraclaw-app --release -j 4
    python3 scripts/s4a_check.py flows            # 保存・衝突・取り消し等をアプリで動かし、ディスクの結果を確かめる
    python3 scripts/s4a_check.py shots <出力先>    # 代表の画面を撮る（窓だけ）
    python3 scripts/s4a_check.py measure          # メモリ・無操作時の CPU・開く時間（裏の窓）

すべて一時フォルダのサンプルのプロジェクト（scripts/s4a_sample_project.py）と一時の設定フォルダで行う。
gateway には繋がない（TERACLAW_DEMO=1）。キーボード・マウスの合成イベントは送らない（操作はアプリの中の
タイマーと環境変数で行う。app/settings.rs の一覧）。実際のリポジトリを開く場合は読むだけで、保存は走らせない。
起動したプロセスは PID を指定して必ず終了させる。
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
import unicodedata
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from list_windows import windows  # noqa: E402
from s2_measure import cpu_seconds, footprint_mb, load_avg, stats  # noqa: E402

ROOT = HERE.parent
BIN = ROOT / "target" / "release" / "teraclaw"


def make_sample(work: Path, big: bool = False) -> Path:
    dest = work / "sample-project"
    args = [sys.executable, "-I", str(HERE / "s4a_sample_project.py"), str(dest)]
    if big:
        args.append("--big")
    subprocess.run(args, check=True, capture_output=True)
    return dest


def launch(env_extra: dict[str, str], log: Path, cfg: Path) -> subprocess.Popen:
    env = dict(os.environ)
    env.pop("TERACLAW_ZEROCLAW_TOKEN", None)
    env.update(
        {
            "TERACLAW_DEMO": "1",
            "TERACLAW_BACKGROUND": "1",
            "TERACLAW_CONFIG_DIR": str(cfg),
            "TERACLAW_EDITOR_LOG": "1",
            "TERACLAW_UI_RESTORE_TABS": "0",
            "TERACLAW_QUIT_SECS": "30",
            "TERACLAW_LAUNCH_NS": str(time.time_ns()),
        }
    )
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


def wait_for(log: Path, needle: str, timeout: float) -> bool:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if log.exists() and needle in log.read_text(errors="replace"):
            return True
        time.sleep(0.05)
    return False


def history(cfg: Path) -> list[dict]:
    idx = cfg / "history" / "index.jsonl"
    if not idx.exists():
        return []
    return [json.loads(l) for l in idx.read_text().splitlines() if l.strip()]


def blob(cfg: Path, rec: dict) -> bytes | None:
    p = cfg / "history" / "blobs" / rec["id"]
    return p.read_bytes() if p.exists() else None


def run(name: str, work: Path, env: dict[str, str], secs: float, during=None) -> tuple[Path, Path, str]:
    cfg = work / f"cfg-{name}"
    log = work / f"{name}.log"
    proc = launch(env, log, cfg)
    try:
        if during:
            during(log)
        end = time.monotonic() + secs
        while time.monotonic() < end and proc.poll() is None:
            time.sleep(0.1)
    finally:
        stop(proc)
    return cfg, log, log.read_text(errors="replace")


def flows() -> dict:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4a-flows-"))
    res: dict = {"work": str(work), "load_avg": load_avg()}
    try:
        sample = make_sample(work)
        base = {"TERACLAW_UI_FILES_OPEN": str(sample), "TERACLAW_QUIT_SECS": "20"}

        # A. CRLF のファイルに改行を含む文字を入れて保存 → CRLF にそろい、記録が 1 件
        f = sample / "text/windows_crlf.txt"
        orig = f.read_bytes()
        cfg, _, out = run("crlf_insert", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "text/windows_crlf.txt",
                                                  "TERACLAW_UI_EDITOR_CURSOR": "3:1",
                                                  "TERACLAW_UI_EDITOR_INSERT": "追加の行\\n",
                                                  "TERACLAW_UI_EDITOR_SAVE_AFTER": "3"}, 5)
        h = history(cfg)
        res["A_crlf_insert"] = {
            "saved_ok": "editor_save result=ok" in out,
            "disk_is_expected": f.read_bytes() == "line 1\r\nline 2\r\n追加の行\r\n日本語\r\n".encode(),
            "history_records": len(h),
            "history_blob_is_original": bool(h) and blob(cfg, h[-1]) == orig,
            "nothing_in_project_dir": not any(p.name.endswith(".tmp") for p in f.parent.iterdir()),
        }

        # B. LF のファイルで Enter のアクション → LF のまま（打った改行は LF）
        f = sample / "src/util.rs"
        before = f.read_bytes()
        cfg, _, out = run("lf_enter", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "src/util.rs",
                                               "TERACLAW_UI_EDITOR_CURSOR": "1:9",
                                               "TERACLAW_UI_EDITOR_ENTER_AFTER": "2.5",
                                               "TERACLAW_UI_EDITOR_SAVE_AFTER": "4"}, 6)
        after = f.read_bytes()
        res["B_lf_enter"] = {
            "saved_ok": "editor_save result=ok" in out,
            "one_more_newline": after.count(b"\n") == before.count(b"\n") + 1,
            "no_cr": b"\r" not in after,
            "after": after.decode(errors="replace")[:80],
        }

        # C. CRLF のファイルで Enter のアクション → CRLF にそろう
        f = sample / "text/windows_crlf.txt"
        before = f.read_bytes()
        cfg, _, out = run("crlf_enter", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "text/windows_crlf.txt",
                                                 "TERACLAW_UI_EDITOR_CURSOR": "1:7",
                                                 "TERACLAW_UI_EDITOR_ENTER_AFTER": "2.5",
                                                 "TERACLAW_UI_EDITOR_SAVE_AFTER": "4"}, 6)
        after = f.read_bytes()
        res["C_crlf_enter"] = {
            "saved_ok": "editor_save result=ok" in out,
            "one_more_newline": after.count(b"\n") == before.count(b"\n") + 1,
            "all_crlf": after.count(b"\r\n") == after.count(b"\n"),
        }

        # D. 開いた後に外で書き換え → 保存は衝突で止まり、ディスクは外の内容のまま
        f = sample / "docs/日本語のメモ.md"
        external = "外からの変更（エージェント）\n".encode()

        def write_external(log: Path) -> None:
            wait_for(log, "editor_open result=ok", 10)
            time.sleep(0.8)
            f.write_bytes(external)

        cfg, _, out = run("conflict", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "docs/日本語のメモ.md",
                                               "TERACLAW_UI_EDITOR_INSERT": "編集した行\\n",
                                               "TERACLAW_UI_EDITOR_SAVE_AFTER": "3.5"}, 5, write_external)
        res["D_conflict"] = {
            "conflict_reported": "editor_save result=conflict deleted=false" in out,
            "disk_kept_external": f.read_bytes() == external,
            "history_records": len(history(cfg)),
        }

        # E. 衝突 → Overwrite を選ぶ → 書き、上書きした外の内容が記録に残る
        f.write_bytes("最初の内容\n".encode())
        external2 = "外からの変更 2\n".encode()

        def write_external2(log: Path) -> None:
            wait_for(log, "editor_open result=ok", 10)
            time.sleep(0.8)
            f.write_bytes(external2)

        cfg, _, out = run("overwrite", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "docs/日本語のメモ.md",
                                                "TERACLAW_UI_EDITOR_INSERT": "私の編集\\n",
                                                "TERACLAW_UI_EDITOR_SAVE_AFTER": "3",
                                                "TERACLAW_UI_EDITOR_RESOLVE": "overwrite",
                                                "TERACLAW_UI_EDITOR_RESOLVE_AFTER": "1"}, 6, write_external2)
        h = history(cfg)
        res["E_overwrite"] = {
            "conflict_then_ok": "result=conflict" in out and "editor_save result=ok" in out,
            "disk_is_mine": f.read_bytes() == "私の編集\n最初の内容\n".encode(),
            "record_kind": h[-1]["kind"] if h else None,
            "record_keeps_external": bool(h) and blob(cfg, h[-1]) == external2,
        }

        # F. 保存 → Revert Last Save → 元の内容に戻る（記録は 2 件）
        f = sample / "README.md"
        orig = f.read_bytes()
        cfg, _, out = run("revert", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "README.md",
                                             "TERACLAW_UI_EDITOR_INSERT": "取り消す行\\n",
                                             "TERACLAW_UI_EDITOR_SAVE_AFTER": "2.5",
                                             "TERACLAW_UI_EDITOR_REVERT_AFTER": "4.5"}, 6.5)
        h = history(cfg)
        res["F_revert"] = {
            "saved_then_reverted": "editor_save result=ok" in out and "editor_revert result=ok" in out,
            "disk_is_original": f.read_bytes() == orig,
            "history_kinds": [r["kind"] for r in h],
            "editor_reloaded": "editor_reload" in out,
        }

        # G. 編集していないタブ: 外で変わったら静かに読み直す
        f = sample / "src/lib.rs"

        def write_external3(log: Path) -> None:
            wait_for(log, "editor_open result=ok", 10)
            time.sleep(0.8)
            f.write_bytes(b"pub mod util;\n// changed outside\n")

        cfg, _, out = run("reload_clean", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "src/lib.rs",
                                                   "TERACLAW_UI_EDITOR_CHECK_AFTER": "3"}, 4.5, write_external3)
        res["G_reload_clean"] = {
            "changed_not_dirty": "editor_check result=changed dirty=false" in out,
            "reloaded": "editor_reload" in out,
            "no_history": len(history(cfg)) == 0,
        }

        # H. 編集中のタブ: 外で変わっても捨てず、帯で知らせる
        f = sample / "src/util.rs"

        def write_external4(log: Path) -> None:
            wait_for(log, "editor_open result=ok", 10)
            time.sleep(0.8)
            f.write_bytes(b"// changed outside while editing\n")

        cfg, _, out = run("dirty_changed", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "src/util.rs",
                                                    "TERACLAW_UI_EDITOR_INSERT": "// my edit\\n",
                                                    "TERACLAW_UI_EDITOR_CHECK_AFTER": "3"}, 4.5, write_external4)
        res["H_dirty_changed"] = {
            "changed_dirty": "editor_check result=changed dirty=true" in out,
            "not_reloaded": "editor_reload" not in out,
            "disk_is_external": f.read_bytes() == b"// changed outside while editing\n",
        }

        # I. NFD の名前のファイルを保存 → 同じ名前の 1 つだけ
        nfd = unicodedata.normalize("NFD", "がぎぐ_NFD.md")
        cfg, _, out = run("nfd", work, {**base, "TERACLAW_UI_EDITOR_OPEN": f"docs/{nfd}",
                                          "TERACLAW_UI_EDITOR_INSERT": "追記\\n",
                                          "TERACLAW_UI_EDITOR_SAVE_AFTER": "3"}, 4.5)
        names = sorted(p.name for p in (sample / "docs").iterdir())
        res["I_nfd_name"] = {
            "saved_ok": "editor_save result=ok" in out,
            "names": names,
            "nfd_kept": nfd in names and unicodedata.normalize("NFC", nfd) not in names,
            "content": (sample / "docs" / nfd).read_text().startswith("追記\n"),
        }

        # J. 読み取り専用のファイルは保存しない
        f = sample / "text/read_only.txt"
        before = f.read_bytes()
        cfg, _, out = run("readonly", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "text/read_only.txt",
                                               "TERACLAW_UI_EDITOR_INSERT": "x",
                                               "TERACLAW_UI_EDITOR_SAVE_AFTER": "3"}, 4.5)
        res["J_readonly"] = {
            "refused": "editor_save result=readonly" in out,
            "unchanged": f.read_bytes() == before,
            "opened_read_only": "read_only=true" in out,
        }

        # K. シンボリックリンクはリンク先に書き、リンクはそのまま
        link = sample / "link_to_main.rs"
        cfg, _, out = run("symlink", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "link_to_main.rs",
                                              "TERACLAW_UI_EDITOR_INSERT": "// via link\\n",
                                              "TERACLAW_UI_EDITOR_SAVE_AFTER": "3"}, 4.5)
        res["K_symlink"] = {
            "saved_ok": "editor_save result=ok" in out,
            "still_link": link.is_symlink(),
            "target_changed": (sample / "src/main.rs").read_text().startswith("// via link\n"),
        }

        # L. 開かないファイル（バイナリ・UTF-8 でない・20 MB 超）
        cfg, _, out = run("refused", work, {**base, "TERACLAW_UI_EDITOR_OPEN": "assets/image.bin,text/latin1.txt,assets/huge.dat"}, 4)
        res["L_refused"] = {
            "binary": "reason=Binary" in out,
            "not_utf8": "reason=NotUtf8" in out,
            "too_large": "reason=TooLarge" in out,
        }

        # M. 開いているタブ・フォルダの復元（1 回目で開いて終了 → 2 回目は指定なしで起動）
        cfg = work / "cfg-restore"
        log1 = work / "restore1.log"
        p1 = launch({"TERACLAW_UI_FILES_OPEN": str(sample), "TERACLAW_UI_FILES_EXPAND": "src,docs",
                     "TERACLAW_UI_EDITOR_OPEN": "src/main.rs,README.md", "TERACLAW_QUIT_SECS": "3"}, log1, cfg)
        try:
            p1.wait(timeout=15)
        except subprocess.TimeoutExpired:
            stop(p1)
        state = json.loads((cfg / "ui-state.json").read_text()) if (cfg / "ui-state.json").exists() else {}
        log2 = work / "restore2.log"
        p2 = launch({"TERACLAW_QUIT_SECS": "3"}, log2, cfg)
        try:
            p2.wait(timeout=15)
        except subprocess.TimeoutExpired:
            stop(p2)
        out2 = log2.read_text(errors="replace")
        res["M_restore"] = {
            "saved_folders": [Path(x["root"]).name for x in state.get("files", {}).get("folders", [])],
            "saved_expanded": [Path(x).name for f in state.get("files", {}).get("folders", []) for x in f["expanded"]],
            "saved_editor_tabs": [Path(t["path"]).name for t in state.get("editor", {}).get("tabs", [])],
            "reopened_tabs": out2.count("editor_open result=ok"),
        }
        res["ok"] = all(
            all(v is True for k, v in d.items() if isinstance(v, bool))
            for d in res.values()
            if isinstance(d, dict)
        )
    finally:
        # サンプルの読み取り専用を外してから消す
        for p in work.rglob("*"):
            try:
                os.chmod(p, 0o755 if p.is_dir() else 0o644, follow_symlinks=False)
            except (OSError, NotImplementedError):
                pass
        shutil.rmtree(work, ignore_errors=True)
    return res


def shot(out: Path, env: dict[str, str], wait: float, during=None) -> str:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4a-shot-"))
    cfg = work / "cfg"
    log = work / "shot.log"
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
        shutil.rmtree(work, ignore_errors=True)


def shots(dest: Path) -> dict:
    dest.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4a-shots-"))
    res: dict = {}
    try:
        sample = make_sample(work)
        common = {
            "TERACLAW_UI_FILES_OPEN": f"{sample},{ROOT}",
            "TERACLAW_UI_FILES_ACTIVE": "0",
            "TERACLAW_UI_FILES_EXPAND": "src,docs,text,target",
            "TERACLAW_UI_FILES_SELECT": "src/main.rs",
            "TERACLAW_UI_LAYOUT": "left=230,chat=300,right=230,editor=0.74",
        }
        res["light"] = shot(dest / "s4a-light-files-editor.png", {
            **common,
            "TERACLAW_UI_WINDOW": "1440x900",
            "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_EDITOR_OPEN": "docs/日本語のメモ.md,src/main.rs",
            "TERACLAW_UI_EDITOR_PREVIEW": "app/server.py",
            "TERACLAW_UI_EDITOR_ACTIVE": "1",
            "TERACLAW_UI_EDITOR_CURSOR": "6:5",
        }, 4)
        # 日本語の本文の編集（変更ありの印）
        res["light_dirty"] = shot(dest / "s4a-light-japanese-dirty.png", {
            **common,
            "TERACLAW_UI_WINDOW": "1440x900",
            "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs,docs/日本語のメモ.md",
            "TERACLAW_UI_EDITOR_ACTIVE": "1",
            "TERACLAW_UI_EDITOR_CURSOR": "3:1",
            "TERACLAW_UI_EDITOR_INSERT": "ここに日本語で追記した。\\n",
        }, 4)
        # ダーク・衝突の帯
        f = sample / "src/util.rs"

        def ext(log: Path) -> None:
            wait_for(log, "editor_open result=ok", 10)
            time.sleep(0.5)
            f.write_bytes(b"// agent rewrote this file\npub fn double(x: i32) -> i32 { x + x }\n")

        res["dark_conflict"] = shot(dest / "s4a-dark-conflict.png", {
            **common,
            "TERACLAW_UI_WINDOW": "1440x900",
            "TERACLAW_UI_APPEARANCE": "dark",
            "TERACLAW_UI_EDITOR_OPEN": "src/util.rs,Cargo.toml,data/settings.json",
            "TERACLAW_UI_EDITOR_ACTIVE": "0",
            "TERACLAW_UI_EDITOR_INSERT": "// my edit\\n",
            "TERACLAW_UI_EDITOR_SAVE_AFTER": "2.5",
        }, 2.5, ext)
        # 狭い窓・開けないファイル
        res["narrow"] = shot(dest / "s4a-narrow-820x560.png", {
            **common,
            "TERACLAW_UI_WINDOW": "820x560",
            "TERACLAW_UI_LAYOUT": "",
            "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs,assets/image.bin",
            "TERACLAW_UI_EDITOR_ACTIVE": "1",
        }, 4)
        res["git_mode_dark"] = shot(work / "git.png", {
            **common, "TERACLAW_UI_FILES_MODE": "git", "TERACLAW_UI_APPEARANCE": "dark",
        }, 3)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return res


def measure() -> dict:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4a-measure-"))
    res: dict = {"binary_bytes": BIN.stat().st_size, "load_avg": load_avg()}
    try:
        sample = make_sample(work, big=True)
        zeroclaw = Path.home() / "Github" / "zeroclaw"
        folders = [str(sample), str(ROOT)] + ([str(zeroclaw)] if zeroclaw.is_dir() else [])
        # 1 プロジェクトをエディタで開いた状態: 一覧 3,000 件＋チャットのタブ 3＋木（このリポジトリ・zeroclaw を
        # 読み取りだけで開き、いくつか展開）＋エディタのタブ 5（うち 1 つが 1 万行）
        env = {
            "TERACLAW_UI_OPEN": "0,1,2",
            "TERACLAW_UI_ACTIVE_TAB": "0",
            "TERACLAW_UI_FILES_OPEN": ",".join(folders),
            "TERACLAW_UI_FILES_ACTIVE": "2" if len(folders) > 2 else "1",
            "TERACLAW_UI_FILES_EXPAND": "crates,docs,src",
            "TERACLAW_UI_EDITOR_OPEN": ",".join(
                str(sample / p) for p in ["big/lines_10000.rs", "src/main.rs", "README.md", "app/server.py", "docs/日本語のメモ.md"]
            ),
            "TERACLAW_UI_EDITOR_ACTIVE": "0",
            "TERACLAW_MEASURE": "1",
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
            res["idle_cpu_10s_bg"] = None if a is None or b is None else round(b - a, 3)
            res["footprint_t20"] = footprint_mb(proc.pid)
        finally:
            stop(proc)
        res["mem_run_opens"] = [s for s in stats(log) if s["_kind"] in ("editor_open", "editor_first_frame")]
        # 1 万・5 万・20 万行を単独で開く（開く時間・メモリ）
        for n in (10_000, 50_000, 200_000):
            runs = []
            for i in range(2):
                cfg, log = work / f"cfg-big{n}-{i}", work / f"big{n}-{i}.log"
                proc = launch({"TERACLAW_UI_FILES_OPEN": str(sample), "TERACLAW_UI_EDITOR_OPEN": f"big/lines_{n}.rs",
                               "TERACLAW_QUIT_SECS": "40"}, log, cfg)
                try:
                    wait_for(log, "editor_first_frame", 30)
                    time.sleep(4)
                    fp = footprint_mb(proc.pid)
                    a = cpu_seconds(proc.pid)
                    time.sleep(5)
                    b = cpu_seconds(proc.pid)
                finally:
                    stop(proc)
                st = [s for s in stats(log) if s["_kind"] in ("editor_open", "editor_first_frame")]
                runs.append({"stats": st, "footprint": fp,
                             "idle_cpu_5s": None if a is None or b is None else round(b - a, 3)})
            res[f"open_{n}"] = runs
        # 比較: エディタのタブ・フォルダ無し（S3 と同じ画面）
        cfg, log = work / "cfg-base", work / "base.log"
        proc = launch({"TERACLAW_UI_OPEN": "0,1,2", "TERACLAW_UI_ACTIVE_TAB": "0", "TERACLAW_QUIT_SECS": "30"}, log, cfg)
        try:
            time.sleep(10)
            res["baseline_no_files_footprint_t10"] = footprint_mb(proc.pid)
        finally:
            stop(proc)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    res["load_avg_end"] = load_avg()
    return res


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "flows"
    if mode == "flows":
        res = flows()
    elif mode == "shots":
        res = shots(Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "docs" / "steps" / "S4a")
    elif mode == "measure":
        res = measure()
    else:
        print(__doc__, file=sys.stderr)
        return 2
    print(json.dumps(res, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
