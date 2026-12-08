# teraclaw 引き継ぎ書

- 作成日: 2026-12-08
- 経緯: Hermes Agent のデスクトップ版のセッション（2026-12-03〜12-08）で行った検討を、teraclaw の新しいセッションへ引き継ぐ
- 新しいセッションでの読み順: この文書 → [PLAN.md](PLAN.md) → [WISHLIST.md](WISHLIST.md) → gateway 側の `../zeroclaw/PLAN.md`（§8.7〜§8.8、§9、§11.2）
- 正本: 計画・決定・要望の正本は PLAN.md と WISHLIST.md。この文書は経緯と現状の要約であり、食い違ったら PLAN.md を優先する

---

## 1. teraclaw とは

Hermes Agent のような自己改善型のエージェントを、軽く（Rust）、細かくカスタマイズでき、多数のプロジェクトを横断して管理できる形で、自分専用に持つためのプロジェクト。

| 層 | 実体 | 状態 |
|---|---|---|
| gateway（エージェントの本体） | ZeroClaw のフォーク `ikotera/zeroclaw`（ローカル `~/Github/zeroclaw`、ブランチ `main`、タグ `ikotera-v0.7.0`） | 動作中。Claude Max の枠で `claude` CLI 経由で接続、会話中のスキルの自己改善あり |
| カスタム GUI | このリポジトリ `ikotera/teraclaw`（非公開、ローカル `~/Github/teraclaw`） | 計画のみ（PLAN.md、v0.1.0）。コードは未着手 |
| 設定とスキルの持ち出し | `~/.zeroclaw` を git で管理（`../zeroclaw/scripts/ikotera-home.sh`） | 手元の git のみ。GitHub のリポジトリは未作成 |

## 2. 決定事項と理由

| 決定 | 理由 |
|---|---|
| ハーネスは自作しない。ZeroClaw をフォークして足りない機能を足す | ゼロから作ると Hermes の周辺機能の作り直しに数か月かかる。ZeroClaw は Rust で軽く（待機約 16〜40 MB）、承認・サンドボックス・cron・MCP・チャネルが揃っている |
| GUI は Zed や Hermes の画面の組み合わせ・拡張ではなく、専用のカスタム GUI を作る | 利用者の判断。両者に細かな不満点が多い。Zed は1窓1プロジェクトで横断管理が苦手、Hermes の画面（Electron）は約 1.2〜1.5 GB・応答の流し込み中に CPU 約 70% |
| GUI は gateway と分け、共通の窓口（バックエンドの trait）＋ gateway ごとのアダプターにする | 将来 Hermes 等へ置き換え・併用できるようにする（PLAN §4.1、§9.2 Q12） |
| 最初に優先する gateway は ZeroClaw のフォーク | gateway だけで Hermes より約 0.6〜0.9 GB 軽い。メモリ 8 GB の Mac で効く |
| Claude への接続は `claude` CLI を stream-json で使う方式（方式 B、提供元名 `claude_cli`）。道具の呼び出しは XML 方式 | ACP 方式は RSS が大きく、設定を誤ると約 5 万トークンの既定プロンプトに戻る。MCP 方式は ZeroClaw の承認と記録を通らず、スキルの自己改善の前提が崩れる |
| スキルは dotfiles で他のエージェントと共有せず、teraclaw 専用で管理する。ただし設定とスキルを他の環境・クラウドへ持ち出せるようにする | 利用者の判断。他のエージェントを使う機会が少なく、共有の手間に見合わない |
| Electron は使わない。GUI の技術（GPUI／Tauri 2／SwiftUI＋Rust コア）は S0 で計測して決める | 省資源が最優先 |

## 3. gateway（ZeroClaw フォーク）の現状

### 3.1 入っている変更（タグ別）

| 版 | 内容 |
|---|---|
| ikotera-v0.1.0〜0.2.0 | 提供元 `claude_cli`（`crates/zeroclaw-providers/src/claude_cli.rs`、`claude_cli/protocol.rs`）。Claude Max の枠で使える |
| ikotera-v0.3.0〜0.5.0 | プロンプト方式の道具呼び出しをスキル作成・見直しで数える修正（本家 PR #13008・#13009、メンテナー承認済み）、Web 管理画面のビルドと配置、`~/.local/bin/zeroclaw` への入れ替え |
| ikotera-v0.6.0（S6） | 自己改善の最小実装: 会話中の `skill_manage`（create・部分置換の patch・変更前の版の保存 `skills/.history/`・restore）、指示文「Skill Curation」（設定 `[skills.skill_improvement] in_conversation`、既定 false）、gateway `/ws/chat` のターン後の見直し（#11332 の gateway 部分）、ドットで始まるフォルダをスキルとして読まない |
| ikotera-v0.7.0（S7） | 設定とスキルの持ち出し `scripts/ikotera-home.sh`（init・export・import・status・check）、秘密情報の検査（export 時と pre-commit） |

本家への PR 候補は4件（`../zeroclaw/PLAN.md` §8.8）。PR は未作成。

### 3.2 利用者の日常設定（`~/.zeroclaw/config.toml`）

- `prompt_injection_mode = "compact"`、`in_conversation = true`、見直しの発火は1ターン3ラウンド
- 機械的な自動作成は off（名前が長くなる。日本語の依頼では作られない可能性）
- `read_skill`・`skill_manage` は自動承認（利用者が継続を決定: §6.1 Q-a）
- 変更前の設定は `config.toml.bak-s6`

### 3.3 実機での確認結果（Sonnet）

- 1回の指示ではスキルを作らず、利用者が「来月以降もこのやり方で」と確認した時点で `monthly-sales-report` を作った
- 別の会話でスキルを読んで正しく報告し、「列を足して」で該当箇所だけを直した（変更前の版が残る）
- gateway 経由でも応答の後に見直しが走った（直前に会話中で直した場合はクールダウンで書き換えない）
- 品質の課題: 例の行にその回の値が入る、日付入りの経緯の行が本文に混じる、`calculator` の多用

## 4. 計測値（比較の基準）

この Mac: Apple Silicon（M1）、8 コア、メモリ 8 GB。

| 対象 | 値 |
|---|---|
| ZeroClaw gateway 待機中 | Physical footprint 約 15.6 MB、60 秒で CPU 0.02 秒 |
| ZeroClaw gateway 3 会話同時 | ピーク約 26 MB（`claude` の子プロセスは別に最大3個・合計約 365 MB） |
| `claude` CLI 1回 | 約 250〜370 MB、約 2 秒の CPU |
| Hermes gateway（Python） | 約 620〜740 MB（ピーク 1.0 GB）、CPU 中央値コア1つの約 9%（待機中も上位1割で約 37%） |
| Hermes デスクトップ版の画面 | 約 1.2 GB、流し込み中 CPU 約 70% |
| `hermes acp`（Zed からの中継） | 1つ約 180〜200 MB |
| Zed（3 プロジェクト） | 約 1.2 GB |
| 1時間の CPU の内訳 | 張り付きの主因はエージェントが実行したビルド・計算（688 回中 539 回で稼働）。Python の gateway は全体の約 2% |

注意: macOS の RSS は圧縮メモリで小さく出ることがある。比較は `vmmap --summary` の Physical footprint で行う。

## 5. 作業上の注意（ハマりどころ）

### 5.1 ZeroClaw フォークの運用規則

- 本家の `master` は触らず、`upstream/master` から切った `main` で作業する
- PLAN.md・WISHLIST.md・`docs/ikotera/`・`scripts/ikotera-*` は `main` だけに置き、本家への PR には機能の変更だけを載せる（関心事ごとに commit）
- 版は接頭辞付きのタグ `ikotera-vX.Y.Z`。本家の `bump_version.sh` は使わない
- 本家の AGENTS.md・CLAUDE.md は上書きしない（本家規約: unwrap/expect 禁止、利用者向け文言は Fluent、ログは英語、新しい外部面は既定で閉じる）
- commit の author は `ikotera <12778786+ikotera@users.noreply.github.com>`。AI の署名フッターは付けない

### 5.2 ビルドと検証

- macOS 27 の回避策: `CARGO_PROFILE_RELEASE_STRIP=none`、`CARGO_PROFILE_RELEASE_LTO=false`
- clippy は未変更のファイル（`zeroclaw-infra/src/acp_session_store.rs`）で落ちるので `-A clippy::nonminimal_bool` を付ける
- runtime のテストで `relay::local_dial_tests` の2件が既知の失敗（変更前から）
- Web 管理画面は `cargo web build` で生成してから `npm run build`。xtask の初回ビルドは約 50 分
- 入れ替えは `scripts/ikotera-install.sh`（`--no-pull`、`ZEROCLAW_SKIP_WEB=1` で Web を省略）
- 長いビルドはバックグラウンドで実行し、完了の通知を待つ

### 5.3 その他

- gateway は `zeroclaw gateway start`、`127.0.0.1:42617`。Web 画面の配置先は `~/Library/Application Support/zeroclaw/web/dist`
- Homebrew 版（v0.9.0、設定 `/opt/homebrew/var/zeroclaw/config.toml`）は残っているが使っていない。変更しない
- ChatGPT（`openai-codex`）の OAuth ログインも保存済み（有効期限 2026-12-13 頃）

## 6. 未決事項

### 6.1 決定済み（利用者の回答、2026-12-08。すべて yes）

| ID | 論点 | 決定 | 反映状況 |
|---|---|---|---|
| Q-a | `read_skill`・`skill_manage` の自動承認を続けるか | 続ける。書き込み先は workspace の `skills/` に限定、変更前の版が `skills/.history/` に残り restore できる | 設定済み（`~/.zeroclaw/config.toml` の `auto_approve`）。追加作業なし |
| Q-b | スキルの変更を自動で git に commit するか | 自動にする。秘密の検査は pre-commit フックで効かせる | 未実装。gateway 側の次の段階で実装する（`skill_manage` の書き込み後、または見直しの後に `~/.zeroclaw` の git へ commit。`ikotera-home.sh` の検査と整合させる） |
| Q-c | 持ち出し用の GitHub 非公開リポジトリを作るか | 作る。名前は `ikotera/teraclaw-home`（非公開） | 未作成。`gh repo create ikotera/teraclaw-home --private` → `~/.zeroclaw` に remote を足して push（手順は `../zeroclaw/docs/ikotera/usage.md`）。push 前に `scripts/ikotera-home.sh check` で秘密情報が無いことを確かめる |

### 6.2 未決（利用者の回答待ち）

| ID | 論点 | 推奨 |
|---|---|---|
| Q3（PLAN） | Zed と Hermes の GUI の具体的な不満点 | WISHLIST.md に1行ずつ書き足してもらう。S2 の設計の前に必要 |
| Q4・Q5（PLAN） | GUI の技術とモバイル・リモートの方式 | S0 の計測で決める |

## 7. 次にやること

1. WISHLIST.md の末尾に利用者が足した GUI のレイアウトの要望（[layout.svg](layout.svg) の A オーバービュー、B セッション管理、C チャット、D テキストエディタ、E ターミナル、F ファイルツリーと Git、G ステータスバー）を PLAN §7.3 に転記し、§3 の UI 方針と §8.2 のステップ（E ターミナルは現計画では「S6 以降で判断」）に反映する。まだ PLAN には入っていない
2. §6.1 の決定を反映する: `ikotera/teraclaw-home` を作って `~/.zeroclaw` を push（Q-c）、スキルの変更の自動 commit を実装（Q-b）
3. teraclaw の PLAN.md を ZeroClaw 優先に合わせて見直す（S0 の gateway の計測は ZeroClaw 側が済んだので、GUI の技術の計測と、ZeroClaw gateway の API の記録に絞る）
4. S0: GPUI・Tauri 2・SwiftUI の最小の画面で、空の窓・1,000 件の一覧・Markdown の流し込み・1 万行の編集を計測。ZeroClaw gateway（REST `/api/*`、WebSocket `/ws/chat`、ペアリング）の実際のメッセージを `docs/s0/zeroclaw/` に記録
5. gateway 側の残課題（優先度順の案）: スキルの指示文の調整（例の値・日付の混入）、channel・webhook・CLI 対話モードでの見直し、約9分かかった問い合わせの原因、見直しの要約を GUI に届ける、スキルの書式検査

## 8. 関連する場所

| 場所 | 内容 |
|---|---|
| `../zeroclaw/PLAN.md` | gateway の計画と記録（S0〜S7、§11.2 に実測） |
| `../zeroclaw/docs/ikotera/usage.md` | フォークの使い方、持ち出しの手順、remote の足し方 |
| `../zeroclaw/docs/ikotera/s0/` | 接続方式 A・B の比較の記録 |
| `~/.zeroclaw/` | 利用者の日常設定・スキル・記憶（git で持ち出し対象を管理） |
| `~/Github/dotfiles/shared-references/dev/` | 開発の進め方（`workflow.md`、`principles.md`、`stack-selection.md`、`macos-look-and-feel.md`、`templates/`） |
| `~/Github/knowledge-base/02_MOC/Rust製macOSアプリ開発.md` | GPUI と Tauri の勘所 |
| `~/Github/personal-assistant/PLAN.md` | Tauri 2＋Svelte 5 の前例 |
| `~/.hermes/hermes-agent/` | 参考実装（MIT）: 自己改善は `agent/prompt_builder.py`・`agent/turn_finalizer.py`・`tools/skill_manager_tool.py`、gateway の接続は `hermes_cli/gateway_client.py` |
