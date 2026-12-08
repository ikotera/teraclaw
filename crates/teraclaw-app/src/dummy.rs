//! 計測用のダミーデータ（会話の一覧・長い Markdown・1 万行の Rust のソース）。
//! 乱数のクレートを足さないよう、決まった種の線形合同法で作る（毎回同じ内容になる）。

use std::fmt::Write as _;

/// 決まった種から同じ列を出す小さな擬似乱数（線形合同法）。
pub struct Lcg(u64);

impl Lcg {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    /// `0..n` の整数（n が 0 なら 0）。
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        self.next_u32() as usize % n
    }

    pub fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items.get(self.below(items.len())).copied().unwrap_or("")
    }
}

/// 会話の状態（PLAN §3 のサイドバーの印）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Waiting,
    Error,
    Done,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Running => "Running",
            Status::Waiting => "Needs Approval",
            Status::Error => "Error",
            Status::Done => "Done",
        }
    }
}

/// 一覧の1行分。
pub struct Conversation {
    pub title: String,
    pub project: &'static str,
    pub last_message: String,
    pub time: String,
    pub status: Status,
}

const PROJECTS: &[&str] = &[
    "teraclaw",
    "zeroclaw",
    "file-classifier",
    "personal-assistant",
    "knowledge-base",
    "dotfiles",
    "quote_corpus",
    "mouse-dict-ocr",
];

const TOPICS: &[&str] = &[
    "GPUI の一覧の仮想化",
    "gateway の WebSocket の再接続",
    "承認待ちの受け皿の設計",
    "Markdown の流し込みの CPU",
    "tree-sitter の色分けの調整",
    "Cargo のビルドが遅い件",
    "IME の変換中の表示位置",
    "スキルの変更提案の採否",
    "定期実行の失敗の調査",
    "Claude の枠の残量の予測",
    "ファイルの木の再読み込み",
    "差分の部分的な取り込み",
    "設定ファイルの移行",
    "ターミナルの色の再現",
    "テストの失敗の切り分け",
];

const MESSAGES: &[&str] = &[
    "ビルドが通りました。次にテストを足します。",
    "このコマンドの実行を承認してください: cargo build --release",
    "原因は uniform_list の高さの指定漏れでした。",
    "差分を確認しました。2 か所だけ取り込みます。",
    "エラー: 接続が切れました（再試行 3 回目）",
    "計測の結果を PLAN.md §11 に記録しました。",
    "了解です。まず現状のコードを読みます。",
    "The build finished in 2m 31s with 0 warnings.",
    "ロックファイルの競合を解消して push しました。",
    "日本語の入力で候補の窓がずれる件を調べています。",
];

/// `n` 件の会話を作る。
pub fn conversations(n: usize) -> Vec<Conversation> {
    let mut rng = Lcg::new(0x7e7a_c1a3);
    (0..n)
        .map(|i| {
            let status = match rng.below(10) {
                0 => Status::Error,
                1 | 2 => Status::Waiting,
                3..=5 => Status::Running,
                _ => Status::Done,
            };
            let minutes = i * 7 + rng.below(7);
            let time = if minutes < 60 {
                format!("{minutes}m ago")
            } else if minutes < 60 * 24 {
                format!("{}h ago", minutes / 60)
            } else {
                format!("{}d ago", minutes / (60 * 24))
            };
            Conversation {
                title: format!("#{:04} {}", i + 1, rng.pick(TOPICS)),
                project: rng.pick(PROJECTS),
                last_message: rng.pick(MESSAGES).to_string(),
                time,
                status,
            }
        })
        .collect()
}

const SENTENCES: &[&str] = &[
    "GPUI は Zed と同じ描画基盤で、画面の要素を毎フレーム組み立て直す即時モードに近い作りである。",
    "見えている行だけを描けば、一覧の件数が増えてもメモリと CPU はほとんど増えない。",
    "応答の流し込みでは、追記のたびに全文を解析し直さないことが CPU を抑える鍵になる。",
    "Markdown の表やコードブロックは、閉じる前の途中の状態でも崩れずに表示したい。",
    "日本語の文章は1文字あたりのバイト数が多く、文字の途中で切ると panic の原因になる。",
    "The quick brown fox jumps over the lazy dog, while the agent keeps streaming tokens.",
    "言語サーバーは別のプロセスで動くため、画面のメモリとは別に数える。",
    "計測は Physical footprint で行い、RSS は圧縮メモリの影響で小さく出るので使わない。",
];

/// 見出し・箇条書き・コードブロック・表・日本語を含む、約 `target_chars` 文字の Markdown。
pub fn long_markdown(target_chars: usize) -> String {
    let mut rng = Lcg::new(0x5eed_0fad);
    let mut out = String::new();
    let mut section = 0;
    while out.chars().count() < target_chars {
        section += 1;
        let _ = writeln!(out, "## {section}. {}\n", rng.pick(TOPICS));
        for _ in 0..2 {
            for _ in 0..3 {
                out.push_str(rng.pick(SENTENCES));
            }
            out.push_str("\n\n");
        }
        out.push_str("### 手順\n\n");
        for i in 0..4 {
            let _ = writeln!(
                out,
                "- 手順 {}: **{}** を確かめる（`step_{i}`）",
                i + 1,
                rng.pick(TOPICS)
            );
        }
        out.push('\n');
        let _ = writeln!(
            out,
            "```rust\nfn section_{section}(items: &[u32]) -> u64 {{\n    // 合計を返す\n    items.iter().map(|&x| u64::from(x)).sum()\n}}\n```\n"
        );
        out.push_str("| 項目 | 値 | 備考 |\n|---|---:|---|\n");
        for _ in 0..4 {
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                rng.pick(PROJECTS),
                rng.below(10_000),
                rng.pick(&["上限内", "要確認", "未計測", "推測"])
            );
        }
        out.push('\n');
        let _ = writeln!(out, "> {}\n", rng.pick(SENTENCES));
    }
    out
}

/// 約 `lines` 行の Rust のソース（構文として正しい形を保つ）。
pub fn rust_source(lines: usize) -> String {
    let mut out =
        String::from("//! 計測用に生成したダミーのソース。\n\nuse std::collections::HashMap;\n\n");
    let mut count = 4;
    let mut i = 0;
    while count < lines {
        let _ = write!(
            out,
            "/// 項目 {i} を処理する（日本語のコメントを含む）。\n\
#[derive(Debug, Clone, Default)]\n\
pub struct Item{i} {{\n    pub id: u64,\n    pub name: String,\n    pub tags: Vec<String>,\n}}\n\n\
impl Item{i} {{\n    pub fn new(id: u64) -> Self {{\n        Self {{ id, name: format!(\"item-{{id}}\"), tags: Vec::new() }}\n    }}\n\n\
\x20   pub fn score(&self, weights: &HashMap<String, f64>) -> f64 {{\n        let mut total = 0.0;\n        for tag in &self.tags {{\n            if let Some(w) = weights.get(tag) {{\n                total += w * {i}.0;\n            }}\n        }}\n        total / (self.tags.len().max(1) as f64)\n    }}\n}}\n\n"
        );
        count += 24; // 1 項目あたりの行数
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(conversations(1000).len(), 1000);
        let md = long_markdown(20_000);
        assert!(md.chars().count() >= 20_000);
        let src = rust_source(10_000);
        assert!(src.lines().count() >= 10_000);
        // impl の中のメソッドが字下げされている（行末の継続の記号で先頭の空白が消えない）
        assert!(src.contains("\n    pub fn score("));
    }
}
