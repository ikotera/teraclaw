# teraclaw

AI エージェント（Claude Code・Codex・Gemini）向けの入口。詳細はすべて PLAN.md にある。

## 最初に読む

1. `PLAN.md`（唯一の正本。目的・仕様・要望一覧・ステップ・版・計測・気づきの台帳）
   - 利用者の要望の原文は `WISHLIST.md`（1行1要望で行頭にハイフンを付けない。要望の間に空白行。補足は空白行なしの改行＋半角スペース2つ＋`- `）
2. dotfiles の開発規約（ローカル `~/Github/dotfiles/shared-references/dev/`、クラウド `~/dotfiles/shared-references/dev/`）: `workflow.md`・`principles.md`・`versioning.md`。読めない環境では下の「規則の要約」に従う。

## 規則の要約

- 要望は WISHLIST.md から PLAN §7 に転記し、§8 のステップに割り当ててから実装する。チャットでの依頼は WISHLIST.md に1項目足してから転記する。
- コア（GUI・OS 非依存）を先に作り、単体テストで固める。データを壊しうる処理は 計画 → プレビュー → 記録 → 実行 → 取り消し。
- 省資源: UI のスレッドで重い処理をしない。性能に関わる変更は計測して PLAN §11 に記録する。
- 見た目と操作感は参照アプリ（PLAN 冒頭）に合わせる。
- ステップを完了するたびに版を上げ（`scripts/bump_version.sh minor|patch|major`）、報告の先頭に `版: vX → vY` と書く。メインの画面に版を常に表示する。
- PLAN.md を更新してから commit し、`git push origin main --follow-tags` する。push 先のリポジトリとブランチを報告する。
- 実装の依頼では、push の後に、下の手順で利用者が使う場所（macOS アプリは `/Applications`）の古い版を置き換えるまで行う（利用者が不要と言ったときを除く）。
- 他のプロジェクトにも役立つ気づきは PLAN §12 に1行書き、たまったら knowledge-base へ distill する。

## コマンド

```bash
cargo test                                  # コア・CLI の単体テスト（GUI を含まない既定のビルド対象）
cargo test -p teraclaw-app                  # GUI のクレートの単体テスト（GUI をビルドする）
cargo clippy --all-targets
cargo clippy -p teraclaw-app --all-targets
cargo build -p teraclaw-app --release -j 4  # GUI のリリースビルド（メモリ 8 GB のため並列は 4。ビルドを並行させない）
TERACLAW_DEMO=1 target/release/teraclaw     # デモのデータ（3 プロジェクト×1,000 件）で開く。gateway に繋がない
target/release/teraclaw measure list        # S0 の計測用の画面（empty / list / stream / editor）
python3 scripts/s2_measure.py bg            # S2 の計測（デモ。窓は前面に出さない。fg は前面に出す）
python3 scripts/s2_screenshot.py 出力.png TERACLAW_UI_SORT=project  # 初期状態を指定して窓だけを撮る
scripts/bump_version.sh minor               # 版を上げて commit・タグ
scripts/bundle.sh                           # dist/teraclaw.app を作る
scripts/bundle.sh --install                 # .app を作って /Applications に入れる
```

## 引き継ぎ

新しいセッションでは、着手前に HANDOFF.md（経緯・決定・現状・注意点）を読み、続けて PLAN.md・WISHLIST.md を読む。
