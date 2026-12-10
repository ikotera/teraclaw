#!/usr/bin/env python3
"""S4c: テーマと外観の追従・字体と行間・自動保存・Markdown のソース⇄プレビュー・木のファイル操作と ⌘Z・⌘P
の確認、画面の撮影、計測。

    cargo build -p teraclaw-app --release -j 4
    python3 -I scripts/s4c_check.py flows            # 一時フォルダでアプリを動かし、ディスクと記録の結果を確かめる
    python3 -I scripts/s4c_check.py shots <出力先>    # 代表の画面を撮る（窓だけ）
    python3 -I scripts/s4c_check.py measure          # メモリ・無操作時の CPU・⌘P の走査と一致の時間（裏の窓）

S4a・S4b と同じ方式: 操作はアプリの中のタイマーと環境変数（app/settings.rs の一覧）で再生し、キーボード・
マウスの合成イベントは送らない。設定フォルダ・試験のファイル・ゴミ箱（TERACLAW_TRASH_DIR）はすべて一時
フォルダ。gateway には繋がない（TERACLAW_DEMO=1）。テーマは利用者の matlab-themes の MATLAB.json を
一時フォルダに写して使う（原本は読むだけ）。OS の外観は変えない（アプリの中で Theme::change を呼ぶ）。
"""

from __future__ import annotations

import json
import os
import shutil
import stat as statmod
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from s2_measure import cpu_seconds, footprint_mb, load_avg, stats  # noqa: E402
from s4b_check import history, kinds, launch, run, shot, stop, wait_for  # noqa: E402

ROOT = HERE.parent
USER_THEME = Path.home() / "Github" / "matlab-themes" / "zed" / "MATLAB.json"


def make_project(work: Path, name: str = "proj") -> Path:
    p = work / name
    (p / "src").mkdir(parents=True)
    (p / "docs").mkdir()
    (p / "target" / "debug").mkdir(parents=True)
    (p / ".gitignore").write_text("target/\n*.log\n")
    (p / "src" / "main.rs").write_text("// comment\nfn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n")
    (p / "src" / "app.rs").write_text("".join(f"pub fn f{i}() -> u32 {{ {i} }}\n" for i in range(40)))
    (p / "notes.txt").write_text("first line\nsecond line\n")
    (p / "target" / "debug" / "big.bin").write_text("ignored\n")
    (p / "x.log").write_text("ignored\n")
    md = ["# Title", "", "Intro paragraph.", ""]
    for i in range(1, 31):
        md += [f"## Section {i}", "", f"Paragraph {i} with **bold** and `code`.", ""]
    md += ["```rust", "fn main() {}", "```", ""]
    (p / "docs" / "guide.md").write_text("\n".join(md))
    (p / "docs" / "日本語.md").write_text("# 見出し\n\n本文。\n")
    return p


def make_cfg(work: Path, name: str, editor: dict | None = None, theme: bool = True) -> Path:
    cfg = work / f"cfg-{name}"
    (cfg / "themes").mkdir(parents=True, exist_ok=True)
    if theme and USER_THEME.exists():
        shutil.copyfile(USER_THEME, cfg / "themes" / "MATLAB.json")
    if editor is not None:
        (cfg / "settings.json").write_text(json.dumps({"editor": editor}))
    return cfg


def ops_journal(cfg: Path) -> list[dict]:
    p = cfg / "file-ops" / "journal.jsonl"
    if not p.exists():
        return []
    return [json.loads(line) for line in p.read_text().splitlines() if line.strip()]


def flows() -> dict:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4c-flows-"))
    res: dict = {"work": str(work), "load_avg": load_avg(), "user_theme_found": USER_THEME.exists()}
    try:
        # A: テーマ（LightMATLAB で始め、外観をダークに切り替える → DarkMATLAB）
        proj = make_project(work, "proj-a")
        make_cfg(work, "theme")
        cfg, log, st, _ = run("theme", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs",
            "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_APPEARANCE_SWITCH": "dark",
            "TERACLAW_UI_APPEARANCE_SWITCH_AFTER": "3",
            "TERACLAW_QUIT_SECS": "8",
        }, 8)
        th = kinds(st, "editor_theme")
        start = next((s for s in th if s.get("when") == "start"), {})
        switch = next((s for s in th if s.get("when") == "switch"), {})
        res["A_theme"] = {
            "start": start,
            "switch": switch,
            "light_at_start": start.get("highlight") == "LightMATLAB" and start.get("mode") == "light",
            "dark_after_switch": switch.get("highlight") == "DarkMATLAB" and switch.get("mode") == "dark",
            "colors_changed": bool(start) and bool(switch) and start.get("editor_bg") != switch.get("editor_bg"),
        }
        # A2: テーマのファイルが無い → Kit の既定の色、知らせを出す（起動は止まらない）
        make_cfg(work, "notheme", theme=False)
        cfg, log, st, _ = run("notheme", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_APPEARANCE": "dark",
            "TERACLAW_QUIT_SECS": "4",
        }, 4)
        text = log.read_text(errors="replace")
        start = next((s for s in kinds(st, "editor_theme") if s.get("when") == "start"), {})
        res["A2_no_theme_file"] = {
            "start": start,
            "default_colors": start.get("highlight") not in (None, "DarkMATLAB", "LightMATLAB"),
            "warned": "was not found" in text,
        }

        # B: 字体・行間（settings.json）
        make_cfg(work, "font", {"font_family": "Menlo", "font_size": 16, "line_height": 1.8})
        cfg, log, st, _ = run("font", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs",
            "TERACLAW_QUIT_SECS": "5",
        }, 5)
        style = kinds(st, "editor_style")[:1]
        make_cfg(work, "font-default", {})
        cfg, log, st2, _ = run("font-default", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs",
            "TERACLAW_QUIT_SECS": "5",
        }, 5)
        style0 = kinds(st2, "editor_style")[:1]
        lh = float(style[0]["line_height_px"].strip("Some()")) if style and "Some" in style[0].get("line_height_px", "") else None
        lh0 = float(style0[0]["line_height_px"].strip("Some()")) if style0 and "Some" in style0[0].get("line_height_px", "") else None
        res["B_font"] = {
            "custom": style,
            "default": style0,
            "custom_line_height_is_16x1_8": lh is not None and abs(lh - 28.8) < 1.0,
            "differs_from_default": lh is not None and lh0 is not None and lh != lh0,
        }

        # C: 自動保存（フォーカスが外れたら）→ 続けての自動保存は記録 1 件 → Revert Last Save で最初の前に戻る
        proj = make_project(work, "proj-c")
        orig = (proj / "notes.txt").read_text()
        make_cfg(work, "autosave", {})
        got_c: dict = {}

        def during_c(log: Path) -> dict:
            if wait_for(log, "editor_save result=ok", 8):
                time.sleep(0.3)
                got_c["after_first"] = (proj / "notes.txt").read_text()
            mark = len(log.read_text(errors="replace"))
            if wait_for(log, "editor_save result=ok", 8, mark):
                time.sleep(0.3)
                got_c["after_second"] = (proj / "notes.txt").read_text()
                got_c["history_after_second"] = [r["kind"] for r in history(cfg_c)]
            if wait_for(log, "editor_revert", 8):
                time.sleep(0.3)
                got_c["after_revert"] = (proj / "notes.txt").read_text()
            return {}

        cfg_c = work / "cfg-autosave"
        cfg, log, st, _ = run("autosave", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_CURSOR": "1:1",
            "TERACLAW_UI_EDITOR_TYPE": "A|B",
            "TERACLAW_UI_EDITOR_TYPE_AFTER": "2",
            "TERACLAW_UI_EDITOR_TYPE_EVERY": "2.5",
            "TERACLAW_UI_EDITOR_BLUR_AFTER": "3,5.5",
            "TERACLAW_UI_EDITOR_REVERT_AFTER": "8",
            "TERACLAW_QUIT_SECS": "10",
        }, 10, during_c)
        saves = kinds(st, "editor_save")
        res["C_autosave_focus"] = {
            "saves": saves,
            "autosave_logs": kinds(st, "autosave")[:4],
            "first_written": got_c.get("after_first") == "A" + orig,
            "second_written": got_c.get("after_second") == "AB" + orig,
            "second_merged": any(s.get("merged") == "true" for s in saves),
            "one_record_for_two_autosaves": got_c.get("history_after_second") == ["auto_save"],
            "revert_goes_before_first_autosave": got_c.get("after_revert") == orig,
            "history_final": [r["kind"] for r in history(cfg)],
            "no_tmp_left": not any(p.name.endswith(".tmp") for p in proj.rglob("*")),
        }

        # C2: 外で書き換えられていたら自動保存しない（衝突の帯）
        proj = make_project(work, "proj-c2")
        make_cfg(work, "autosave-conflict", {})
        external = "written by another agent\n"

        def during_c2(log: Path) -> dict:
            if wait_for(log, "editor_open result=ok", 8):
                time.sleep(2.5)
                (proj / "notes.txt").write_text(external)
            return {}

        cfg, log, st, _ = run("autosave-conflict", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_GIT_WATCH": "0",
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_TYPE": "mine ",
            "TERACLAW_UI_EDITOR_TYPE_AFTER": "1.5",
            "TERACLAW_UI_EDITOR_BLUR_AFTER": "4.5",
            "TERACLAW_QUIT_SECS": "7",
        }, 7, during_c2)
        res["C2_autosave_conflict"] = {
            "saves": kinds(st, "editor_save"),
            "conflict": any(s.get("result") == "conflict" for s in kinds(st, "editor_save")),
            "disk_is_external": (proj / "notes.txt").read_text() == external,
            "no_history": history(cfg) == [],
        }

        # C3: 読み取り専用のファイルは自動保存しない
        proj = make_project(work, "proj-c3")
        ro = proj / "notes.txt"
        ro.chmod(0o444)
        make_cfg(work, "autosave-ro", {})
        cfg, log, st, _ = run("autosave-ro", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_TYPE": "nope ",
            "TERACLAW_UI_EDITOR_BLUR_AFTER": "3.5",
            "TERACLAW_QUIT_SECS": "6",
        }, 6)
        ro.chmod(0o644)
        # 読み取り専用のタブは入力を受け付けない（S4a）ので、変更なしとして自動保存の判定まで来ない。
        # 判定の「読み取り専用なら保存しない」はコアの試験（autosave::tests）で確かめる
        res["C3_read_only"] = {
            "autosave": kinds(st, "autosave"),
            "no_save_attempt": not any(s.get("result") == "save" for s in kinds(st, "autosave")),
            "opened_read_only": any(s.get("read_only") == "true" for s in kinds(st, "editor_open")),
            "disk_unchanged": ro.read_text() == "first line\nsecond line\n",
            "no_history": history(cfg) == [],
        }

        # C4: 自動保存を止める（"off"）・C5: 編集が止まって 800 ms 後・C6: 窓が裏に回ったら
        proj = make_project(work, "proj-c4")
        make_cfg(work, "autosave-off", {"autosave": "off"})
        cfg, log, st, _ = run("autosave-off", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_TYPE": "off ",
            "TERACLAW_UI_EDITOR_BLUR_AFTER": "3.5",
            "TERACLAW_UI_EDITOR_DEACTIVATE_AFTER": "4",
            "TERACLAW_QUIT_SECS": "6",
        }, 6)
        res["C4_off"] = {
            "skipped_off": any(s.get("reason") == "off" for s in kinds(st, "autosave")),
            "disk_unchanged": (proj / "notes.txt").read_text() == "first line\nsecond line\n",
        }
        proj = make_project(work, "proj-c5")
        make_cfg(work, "autosave-delay", {"autosave": {"after_delay": {"milliseconds": 800}}})
        cfg, log, st, _ = run("autosave-delay", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_TYPE": "delay ",
            "TERACLAW_QUIT_SECS": "5",
        }, 5)
        res["C5_after_delay"] = {
            "autosave": kinds(st, "autosave")[:2],
            "saved_without_blur": (proj / "notes.txt").read_text() == "delay first line\nsecond line\n",
            "trigger_idle": any(s.get("trigger") == "Idle" for s in kinds(st, "autosave")),
        }
        proj = make_project(work, "proj-c6")
        make_cfg(work, "autosave-window", {"autosave": "on_window_change"})
        cfg, log, st, _ = run("autosave-window", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "notes.txt",
            "TERACLAW_UI_EDITOR_TYPE": "win ",
            "TERACLAW_UI_EDITOR_BLUR_AFTER": "3",
            "TERACLAW_UI_EDITOR_DEACTIVATE_AFTER": "4.5",
            "TERACLAW_QUIT_SECS": "7",
        }, 7)
        saves = kinds(st, "autosave")
        res["C6_on_window_change"] = {
            "autosave": saves,
            "saved_on_deactivate": any(s.get("trigger") == "WindowDeactivated" and s.get("result") == "save" for s in saves),
            "not_on_focus_lost": not any(s.get("trigger") == "FocusLost" and s.get("result") == "save" for s in saves),
            "disk": (proj / "notes.txt").read_text() == "win first line\nsecond line\n",
        }

        # D: Markdown のソース ⇄ プレビュー（40 行目にカーソル → プレビュー → ソース）
        proj = make_project(work, "proj-d")
        make_cfg(work, "md", {})
        cfg, log, st, _ = run("md", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "docs/guide.md",
            "TERACLAW_UI_EDITOR_CURSOR": "81:1",
            "TERACLAW_UI_MD_TOGGLE_AFTER": "3,6",
            "TERACLAW_QUIT_SECS": "8",
        }, 8)
        text = (proj / "docs" / "guide.md").read_text()
        line81 = sum(len(l) + 1 for l in text.split("\n")[:80])
        toggles = kinds(st, "md_toggle")
        reveal = kinds(st, "md_reveal")[:1]
        back = next((s for s in toggles if s.get("to") == "source"), {})

        def num(v):
            try:
                return int(v)
            except (TypeError, ValueError):
                return None

        before, after = num(back.get("cursor_before")), num(back.get("cursor_after"))
        res["D_markdown"] = {
            "toggles": toggles,
            "reveal": reveal,
            "cursor_offset_line81": line81,
            "revealed": bool(reveal) and reveal[0].get("ok") == "true",
            # 利用者がプレビューを動かしていない（隠れた窓で位置合わせが済まず先頭のままでも）:
            # ソースへ戻ったカーソルは元の 81 行目のまま
            "not_interacted": back.get("interacted") == "false",
            "cursor_before_is_line81": before == line81,
            "cursor_kept_on_return": after is not None and after == line81,
            "file_unchanged": (proj / "docs" / "guide.md").read_text() == text,
        }

        # E: 木のファイル操作 → ⌘Z を順に（記録・取り消し・エディタのタブのパスの追従）
        proj = make_project(work, "proj-e")
        trash = work / "trash-e"
        make_cfg(work, "ops", {})
        script = [
            "new_file:src/new.txt",
            "rename:src/new.txt=renamed.txt",
            "move:src/renamed.txt>docs",
            "new_folder:docs/sub",
            "rename:src/main.rs=entry.rs",
            "trash:docs/renamed.txt",
            "undo",  # trash
            "undo",  # rename main.rs
            "undo",  # new folder
            "undo",  # move
            "undo",  # rename
            "undo",  # new file
        ]
        snaps: list[dict] = []

        def snap() -> dict:
            return {
                "src_new": (proj / "src" / "new.txt").exists(),
                "src_renamed": (proj / "src" / "renamed.txt").exists(),
                "docs_renamed": (proj / "docs" / "renamed.txt").exists(),
                "docs_sub": (proj / "docs" / "sub").is_dir(),
                "main": (proj / "src" / "main.rs").exists(),
                "entry": (proj / "src" / "entry.rs").exists(),
                "trash_items": sorted(p.name for p in trash.iterdir()) if trash.exists() else [],
            }

        def during_e(log: Path) -> dict:
            for i in range(len(script)):
                need = i + 1
                end = time.monotonic() + 6
                while time.monotonic() < end:
                    t = log.read_text(errors="replace")
                    if t.count("TERACLAW_STAT fileop ") + t.count("TERACLAW_STAT fileop_undo ") >= need:
                        break
                    time.sleep(0.05)
                time.sleep(0.2)
                snaps.append(snap())
            return {}

        cfg, log, st, _ = run("ops", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_FILES_EXPAND": "src,docs",
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs",
            "TERACLAW_TRASH_DIR": str(trash),
            "TERACLAW_UI_FILES_OPS": ";".join(script),
            "TERACLAW_UI_FILES_OPS_AFTER": "3",
            "TERACLAW_UI_FILES_OPS_EVERY": "1.2",
            "TERACLAW_QUIT_SECS": str(3 + 1.2 * len(script) + 3),
        }, 3 + 1.2 * len(script) + 3, during_e)
        ops_log = kinds(st, "fileop") + kinds(st, "fileop_undo")
        ui_tabs = []
        ui = cfg / "ui-state.json"
        if ui.exists():
            try:
                ui_tabs = [t["path"] for t in json.loads(ui.read_text()).get("editor", {}).get("tabs", [])]
            except Exception:  # noqa: BLE001
                pass
        expect = [
            dict(src_new=True),
            dict(src_new=False, src_renamed=True),
            dict(src_renamed=False, docs_renamed=True),
            dict(docs_sub=True),
            dict(main=False, entry=True),
            dict(docs_renamed=False),
            dict(docs_renamed=True),
            dict(main=True, entry=False),
            dict(docs_sub=False),
            dict(docs_renamed=False, src_renamed=True),
            dict(src_renamed=False, src_new=True),
            dict(src_new=False),
        ]
        step_ok = [
            i < len(snaps) and all(snaps[i].get(k) == v for k, v in e.items())
            for i, e in enumerate(expect)
        ]
        jr = ops_journal(cfg)
        res["E_file_ops"] = {
            "ops": [(s.get("_kind"), s.get("kind"), s.get("result")) for s in ops_log],
            "steps_ok": step_ok,
            "all_steps_ok": all(step_ok),
            "trash_preview": kinds(st, "fileop_preview"),
            "trash_empty_after_undo": snaps[-1]["trash_items"] == [] if snaps else False,
            "journal_done": sum(1 for e in jr if e.get("event") == "done"),
            "journal_undone": sum(1 for e in jr if e.get("event") == "undone"),
            "journal_ok": sum(1 for e in jr if e.get("event") == "done") == 6
            and sum(1 for e in jr if e.get("event") == "undone") == 6,
            "editor_tab_followed": any(p.endswith("src/main.rs") for p in ui_tabs),
            "ui_tabs": ui_tabs,
            "back_to_start": snaps[-1] == {
                "src_new": False, "src_renamed": False, "docs_renamed": False, "docs_sub": False,
                "main": True, "entry": False, "trash_items": [],
            } if snaps else False,
        }

        # E2: 取り消しの前に誰かが元の名前にファイルを作った → 取り消さない。保存していない変更のある
        #     ファイルはゴミ箱に入れない。既にある名前には変えない
        proj = make_project(work, "proj-e2")
        trash = work / "trash-e2"
        make_cfg(work, "ops2", {})

        def during_e2(log: Path) -> dict:
            if wait_for(log, "fileop kind=rename result=ok", 10):
                time.sleep(0.2)
                (proj / "notes.txt").write_text("someone else\n")
            return {}

        cfg, log, st, _ = run("ops2", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_EDITOR_OPEN": "src/app.rs",
            "TERACLAW_UI_EDITOR_TYPE": "dirty ",
            "TERACLAW_UI_EDITOR_TYPE_AFTER": "1.5",
            "TERACLAW_TRASH_DIR": str(trash),
            "TERACLAW_UI_FILES_OPS": "rename:notes.txt=n2.txt;undo;trash:src/app.rs;rename:src/main.rs=app.rs",
            "TERACLAW_UI_FILES_OPS_AFTER": "3",
            "TERACLAW_UI_FILES_OPS_EVERY": "1.5",
            "TERACLAW_QUIT_SECS": "10",
        }, 10, during_e2)
        un = kinds(st, "fileop_undo")
        res["E2_conflicts"] = {
            "ops": [(s.get("_kind"), s.get("kind"), s.get("result"), s.get("reason", "")[:40]) for s in kinds(st, "fileop") + un],
            "undo_refused": any(s.get("result") == "error" and "Changed" in s.get("reason", "") for s in un),
            "both_files_kept": (proj / "n2.txt").read_text() == "first line\nsecond line\n"
            and (proj / "notes.txt").read_text() == "someone else\n",
            "dirty_not_trashed": (proj / "src" / "app.rs").exists() and not trash.exists(),
            "refused_unsaved": any(s.get("reason") == "unsaved" for s in kinds(st, "fileop")),
            "collision_refused": (proj / "src" / "main.rs").exists()
            and any(s.get("result") == "error" and "AlreadyExists" in s.get("reason", "") for s in kinds(st, "fileop")),
        }

        # E3: 記録を書けない（`file-ops` がファイルで、フォルダを作れない）→ どの操作もディスクを変えない。
        #     前回の途中で止まった操作（予定だけの行）→ 起動時に知らせ、取り消しの対象から外す
        proj = make_project(work, "proj-e3")
        trash = work / "trash-e3"
        cfg_bad = make_cfg(work, "ops-nolog", {})
        (cfg_bad / "file-ops").write_text("not a folder\n")
        before = {str(p.relative_to(proj)): (p.read_bytes() if p.is_file() else b"<dir>") for p in proj.rglob("*")}
        cfg, log, st, _ = run("ops-nolog", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_TRASH_DIR": str(trash),
            "TERACLAW_UI_FILES_OPS": "new_file:a.txt;new_folder:d;rename:notes.txt=n2.txt;move:notes.txt>docs;trash:notes.txt",
            "TERACLAW_UI_FILES_OPS_AFTER": "2.5",
            "TERACLAW_UI_FILES_OPS_EVERY": "0.8",
            "TERACLAW_QUIT_SECS": "8",
        }, 8)
        after = {str(p.relative_to(proj)): (p.read_bytes() if p.is_file() else b"<dir>") for p in proj.rglob("*")}
        ops_e3 = kinds(st, "fileop")
        cfg_pending = make_cfg(work, "ops-pending", {})
        (cfg_pending / "file-ops").mkdir()
        pending_line = {
            "event": "intent", "id": "crash-1", "time_ms": 1, "kind": "rename",
            "from": str(proj / "notes.txt"), "to": str(proj / "n3.txt"), "is_dir": False,
        }
        (cfg_pending / "file-ops" / "journal.jsonl").write_text(json.dumps(pending_line) + "\n")
        cfg, log, st2, _ = run("ops-pending", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_QUIT_SECS": "4",
        }, 4)
        jr = ops_journal(cfg_pending)
        res["E3_journal_safety"] = {
            "ops": [(s.get("kind"), s.get("result"), s.get("reason", "")[:30]) for s in ops_e3],
            "all_refused": len(ops_e3) == 5 and all(s.get("result") == "error" and "Journal" in s.get("reason", "") for s in ops_e3),
            "disk_unchanged": before == after,
            "trash_untouched": not trash.exists(),
            "unresolved_reported": any(s.get("count") == "1" for s in kinds(st2, "fileop_unresolved")),
            "abandoned_recorded": any(e.get("event") == "abandoned" and e.get("id") == "crash-1" for e in jr),
        }

        # F: ⌘P（.gitignore の対象を出さない、あいまい一致で開く）
        proj = make_project(work, "proj-f")
        make_cfg(work, "finder", {})
        cfg, log, st, _ = run("finder", work, {
            "TERACLAW_UI_FILES_OPEN": str(proj),
            "TERACLAW_UI_FINDER_QUERY": "gde",
            "TERACLAW_UI_FINDER_AFTER": "2.5",
            "TERACLAW_UI_FINDER_OPEN": "0",
            "TERACLAW_QUIT_SECS": "7",
        }, 7)
        scan = kinds(st, "finder_scan")[:1]
        result = kinds(st, "finder_result")[:1]
        opened = kinds(st, "editor_open")
        res["F_finder"] = {
            "scan": scan,
            "result": result,
            "ignored_excluded": bool(scan) and scan[0].get("files") == "6",
            "top_is_guide": bool(result) and result[0].get("top", "").startswith("[\"docs/guide.md\""),
            "opened": opened[:1],
            "opened_ok": any(s.get("result") == "ok" for s in opened),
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


def shots(dest: Path) -> dict:
    dest.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4c-shots-"))
    res: dict = {}
    try:
        common = {
            "TERACLAW_UI_LAYOUT": "left=230,chat=300,right=260,editor=0.74",
            "TERACLAW_UI_WINDOW": "1440x900",
            "TERACLAW_UI_FILES_EXPAND": "src,docs",
        }
        proj = make_project(work, "p1")
        cfg = make_cfg(work, "s1", {"font_size": 14, "line_height": 1.6})
        res["light"] = shot(dest / "s4c-light-matlab.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(proj), "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs,src/app.rs", "TERACLAW_UI_EDITOR_ACTIVE": "0",
        }, 3.5, cfg)
        cfg = make_cfg(work, "s2", {"font_size": 14, "line_height": 1.6})
        res["dark_switched"] = shot(dest / "s4c-dark-after-switch.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(proj), "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_APPEARANCE_SWITCH": "dark", "TERACLAW_UI_APPEARANCE_SWITCH_AFTER": "2",
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs,src/app.rs", "TERACLAW_UI_EDITOR_ACTIVE": "0",
        }, 4.5, cfg)
        cfg = make_cfg(work, "s3", {})
        res["md_preview"] = shot(dest / "s4c-light-markdown-preview.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(proj), "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_EDITOR_OPEN": "docs/guide.md", "TERACLAW_UI_EDITOR_CURSOR": "41:1",
            "TERACLAW_UI_MD_TOGGLE_AFTER": "2",
        }, 4.5, cfg)
        cfg = make_cfg(work, "s4", {})
        res["finder"] = shot(dest / "s4c-dark-finder.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(proj), "TERACLAW_UI_APPEARANCE": "dark",
            "TERACLAW_UI_EDITOR_OPEN": "src/main.rs",
            "TERACLAW_UI_FINDER_QUERY": "rs", "TERACLAW_UI_FINDER_AFTER": "2",
        }, 4.5, cfg)
        cfg = make_cfg(work, "s5", {})
        res["rename_inline"] = shot(dest / "s4c-light-rename-inline.png", {
            **common, "TERACLAW_UI_FILES_OPEN": str(proj), "TERACLAW_UI_APPEARANCE": "light",
            "TERACLAW_UI_FILES_SELECT": "src/app.rs",
            "TERACLAW_UI_FILES_OPS": "rename_open:src/app.rs", "TERACLAW_UI_FILES_OPS_AFTER": "2",
        }, 4, cfg)
        cfg = make_cfg(work, "s6", {})
        res["narrow"] = shot(dest / "s4c-narrow-820x560.png", {
            "TERACLAW_UI_WINDOW": "820x560", "TERACLAW_UI_FILES_EXPAND": "src,docs",
            "TERACLAW_UI_FILES_OPEN": str(proj), "TERACLAW_UI_APPEARANCE": "dark",
            "TERACLAW_UI_EDITOR_OPEN": "docs/日本語.md", "TERACLAW_UI_MD_TOGGLE_AFTER": "2",
        }, 4, cfg)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return res


def measure() -> dict:
    work = Path(tempfile.mkdtemp(prefix="teraclaw-s4c-measure-"))
    res: dict = {"load_avg_start": load_avg()}
    try:
        proj = make_project(work, "p")
        cfg = make_cfg(work, "m", {})
        log = work / "m.log"
        teraclaw = ROOT
        zeroclaw = Path.home() / "Github" / "zeroclaw"
        roots = [str(proj), str(teraclaw)] + ([str(zeroclaw)] if zeroclaw.is_dir() else [])
        proc = launch({
            "TERACLAW_UI_FILES_OPEN": ",".join(roots),
            "TERACLAW_UI_FILES_EXPAND": "src,docs",
            "TERACLAW_UI_EDITOR_OPEN": "docs/guide.md,src/main.rs,src/app.rs",
            "TERACLAW_UI_EDITOR_ACTIVE": "0",
            "TERACLAW_UI_MD_TOGGLE_AFTER": "3",
            "TERACLAW_UI_FINDER_QUERY": "editor",
            "TERACLAW_UI_FINDER_AFTER": "4",
            "TERACLAW_QUIT_SECS": "40",
        }, log, cfg)
        try:
            time.sleep(12)
            res["footprint_12s"] = footprint_mb(proc.pid)
            c0 = cpu_seconds(proc.pid)
            time.sleep(10)
            res["idle_cpu_10s"] = round(cpu_seconds(proc.pid) - c0, 2)
            res["footprint_22s"] = footprint_mb(proc.pid)
        finally:
            stop(proc)
        st = stats(log)
        res["finder_scan"] = kinds(st, "finder_scan")
        res["finder_match"] = kinds(st, "finder_match")
        res["md_reveal"] = kinds(st, "md_reveal")
        # 走査だけ（アプリと同じ上限）: Python で数えた比較の値ではなく、アプリの記録を使う
        res["binary_bytes"] = (ROOT / "target" / "release" / "teraclaw").stat().st_size
        res["load_avg_end"] = load_avg()
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return res


def main() -> None:
    if len(sys.argv) < 2:
        print(__doc__)
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "flows":
        out = flows()
    elif cmd == "shots":
        out = shots(Path(sys.argv[2]) if len(sys.argv) > 2 else Path(tempfile.mkdtemp(prefix="s4c-shots-")))
    elif cmd == "measure":
        out = measure()
    else:
        print(__doc__)
        sys.exit(2)
    print(json.dumps(out, ensure_ascii=False, indent=1, default=str))


if __name__ == "__main__":
    main()
