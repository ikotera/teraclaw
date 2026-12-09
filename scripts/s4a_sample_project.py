#!/usr/bin/env python3
"""S4a: F の Files と D のエディタの確認用に、一時フォルダへサンプルのプロジェクトを作る。

    python3 scripts/s4a_sample_project.py <作る先のフォルダ> [--big]

利用者のファイルには触れない（指定したフォルダの中だけに作る。既にあれば中身を消して作り直すので、
空のフォルダか、このスクリプトが作ったフォルダを指定する）。作る物:

- 各言語のソース（Rust・Python・TypeScript・JSON・TOML・YAML・Markdown・Shell）
- 日本語の名前のファイル（NFC と NFD）と日本語の本文
- 改行が CRLF・混在・末尾の改行なし・BOM 付きのファイル
- 開かないファイル（バイナリ・UTF-8 でない・20 MB を超える）、読み取り専用のファイル、シンボリックリンク
- .gitignore（target/・node_modules/・*.log）とその対象、隠しファイル、ファイルが 2,000 個のフォルダ
- `--big`: 1 万・5 万・20 万行のファイル（`big/`）
"""

from __future__ import annotations

import os
import shutil
import stat
import sys
import unicodedata
from pathlib import Path

MARKER = ".teraclaw-sample"


def rust_lines(n: int) -> str:
    out = ["//! 計測用のソース（自動生成）。日本語のコメントを含む。", ""]
    i = 0
    while len(out) < n:
        out += [
            f"/// 関数 {i} の説明（日本語）",
            f"pub fn item_{i}(x: u64) -> u64 {{",
            f"    let label = \"値 {i}\";",
            "    if x % 2 == 0 { x / 2 } else { 3 * x + 1 }",
            "}",
            "",
        ]
        i += 1
    return "\n".join(out[:n]) + "\n"


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    root = Path(sys.argv[1]).resolve()
    big = "--big" in sys.argv[2:]
    if root.exists():
        if any(root.iterdir()) and not (root / MARKER).exists():
            print(f"{root} は空でなく、このスクリプトが作ったフォルダでもないので止める", file=sys.stderr)
            return 1
        for p in root.rglob("*"):
            try:
                os.chmod(p, 0o755 if p.is_dir() else 0o644, follow_symlinks=False)
            except (OSError, NotImplementedError):
                pass
        shutil.rmtree(root)
    root.mkdir(parents=True)
    (root / MARKER).write_text("created by scripts/s4a_sample_project.py\n")

    def w(rel: str, text: str | bytes, mode: int | None = None) -> Path:
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(text, bytes):
            p.write_bytes(text)
        else:
            p.write_bytes(text.encode("utf-8"))
        if mode is not None:
            os.chmod(p, mode)
        return p

    w(".gitignore", "target/\nnode_modules/\n*.log\n.env\n")
    w(".env", "API_URL=http://127.0.0.1:8080\n")
    w("README.md", "# サンプルのプロジェクト\n\nteraclaw の **S4a** の確認用。\n\n- 日本語の本文\n- `code`\n\n```rust\nfn main() {}\n```\n")
    w("Cargo.toml", "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nserde = \"1\"\n")
    w("src/main.rs", "//! サンプル\n\nuse std::collections::HashMap;\n\n/// 挨拶を返す。\nfn greet(name: &str) -> String {\n    format!(\"こんにちは、{name}さん\")\n}\n\nfn main() {\n    let mut counts: HashMap<&str, u32> = HashMap::new();\n    for w in [\"a\", \"b\", \"a\"] {\n        *counts.entry(w).or_default() += 1;\n    }\n    println!(\"{} {:?}\", greet(\"世界\"), counts);\n}\n")
    w("src/lib.rs", "pub mod util;\n\npub const VERSION: &str = \"0.1.0\";\n")
    w("src/util.rs", "/// 2 倍にする\npub fn double(x: i32) -> i32 {\n    x * 2\n}\n")
    w("app/server.py", "\"\"\"簡単なサーバー\"\"\"\nimport json\n\n\ndef handle(req: dict) -> str:\n    # 日本語のコメント\n    return json.dumps({\"ok\": True, \"path\": req.get(\"path\")})\n\n\nif __name__ == \"__main__\":\n    print(handle({\"path\": \"/\"}))\n")
    w("web/index.ts", "export interface User {\n  id: number;\n  name: string; // 名前\n}\n\nexport function hello(u: User): string {\n  return `Hello, ${u.name}`;\n}\n")
    w("web/app.tsx", "export const App = () => <div className=\"app\">こんにちは</div>;\n")
    w("data/settings.json", "{\n  \"theme\": \"LightMATLAB\",\n  \"font_size\": 13,\n  \"ja\": \"日本語\"\n}\n")
    w("data/config.yaml", "server:\n  port: 8080\n  name: テスト\n")
    w("scripts/run.sh", "#!/bin/sh\necho \"run\"\n", 0o755)
    # 日本語の名前（NFC と NFD）
    w("docs/日本語のメモ.md", "# メモ\n\n日本語の本文です。保存して確かめる。\n")
    nfd = unicodedata.normalize("NFD", "がぎぐ_NFD.md")
    w(f"docs/{nfd}", "# NFD の名前\n\n濁点が分かれた名前のファイル。\n")
    # 改行・BOM
    w("text/windows_crlf.txt", b"line 1\r\nline 2\r\n\xe6\x97\xa5\xe6\x9c\xac\xe8\xaa\x9e\r\n")
    w("text/mixed.txt", b"lf line\ncrlf line\r\nlone cr\rend\n")
    w("text/no_newline.txt", "末尾に改行が無い")
    w("text/bom.txt", b"\xef\xbb\xbfBOM \xe4\xbb\x98\xe3\x81\x8d\n")
    # 開かないもの・読み取り専用・リンク
    w("assets/image.bin", bytes(range(256)) * 4)
    w("text/latin1.txt", "café résumé\n".encode("latin-1"))
    w("text/read_only.txt", "読み取り専用のファイル\n", 0o444)
    (root / "link_to_main.rs").symlink_to("src/main.rs")
    (root / "link_to_src").symlink_to("src")
    huge = root / "assets/huge.dat"
    with open(huge, "wb") as f:
        chunk = b"0123456789abcdef" * 4096
        for _ in range((21 * 1024 * 1024) // len(chunk) + 1):
            f.write(chunk)
    # .gitignore の対象
    w("target/debug/sample", b"\x7fELF fake")
    w("node_modules/pkg/index.js", "module.exports = 1;\n")
    w("server.log", "log line\n")
    # 項目の多いフォルダ
    for i in range(2000):
        w(f"many/file_{i:04}.txt", f"{i}\n")
    if big:
        for n in (10_000, 50_000, 200_000):
            w(f"big/lines_{n}.rs", rust_lines(n))
    print(root)
    return 0


if __name__ == "__main__":
    sys.exit(main())
