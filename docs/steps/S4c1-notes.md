# S4c.1 の記録: Markdown のプレビューがスクロールしない不具合の修正

- 対象: WISHLIST.md「エディタのプレビューモードがスクロールしない不具合を修正してください。」（R-046）
- 版: v0.8.0 → パッチ版の候補（版上げ・commit・push・入れ替えは親が行う）。S4d とは混ぜていない
- 方針: systematic-debugging（原因を確かめてから直す）と test-driven-development（先に失敗する試験）

## 1. 症状と原因（確認済み）

- 症状: ⌘⇧V で出した Markdown のプレビューが、長い文書でも先頭から動かない（ホイール・トラックパッドとも）。
- 原因: `crates/teraclaw-app/src/app/editor.rs` の `toggle_markdown` は状態を
  `TextViewState::markdown(..).scrollable(true)` で作っていたが、描画側の `TextView::new(&st)` には
  `scrollable(true)` を付けていなかった。GPUI Kit（gpui-base 0.13.0 `text/text_view.rs` の描画）は
  **描画のたびに `state.scrollable = self.scrollable;`（要素側の値、既定 false）で状態の指定を上書きする**。
  そのためプレビューは「スクロールしない・中身の高さで伸びる」モードで描かれ、一覧（`list`）が動かない。
- 副次の影響: S4c-notes §5 の 1「プレビューを開いたときにカーソルの段落まで送る処理が効かない」を
  「裏の窓で表示の同期が止まるため」と説明していたが、少なくとも一部はこの上書きが原因だった
  可能性が高い（推測。前面の窓での再確認は §6 の利用者の確認で）。
- 関連: ソースへ戻るときの「利用者が動かしたか」を拾う `on_scroll`（バブル段階）は、TextView の中の一覧が
  先にイベントを処理するため呼ばれなかった（§3 の 2）。

## 2. 再現と切り分け（実際の出力）

実際の GPUI のイベント経路で確かめた。試験は `crates/teraclaw-app/src/app/editor.rs` 末尾の
`preview_scroll_tests`（`gpui-kit` の `test-support` を dev-dependency に追加）。本物の `EditorPanel` を
試験用の窓に載せ、200 段落の Markdown を開き、⌘⇧V と同じ `toggle_markdown` でプレビューにしてから、
`VisualTestContext::simulate_event` に `ScrollEvent`（ホイール相当 `ScrollDelta::Lines`、
トラックパッド相当 `ScrollDelta::Pixels` ＋ `TouchPhase::Started/Moved/Ended`）を送る。
イベントは GPUI の窓の振り分け・ヒット判定を通る。利用者の前面の窓・OS への合成入力・本番設定・gateway には触れていない
（試験用の窓、一時フォルダ、`History` なし）。表示している段落は、プレビューの上端から下へ探して
`source_offset_for_point` で元の位置を引いて見る。

修正前（RED。4 件中 3 件が失敗、1 件はカーソルが動かない場合の保護で成功）:

```
test app::editor::preview_scroll_tests::without_scrolling_the_cursor_returns_unchanged ... ok
test app::editor::preview_scroll_tests::mouse_wheel_scrolls_the_markdown_preview ... FAILED
test app::editor::preview_scroll_tests::scroll_then_back_to_source_puts_the_cursor_near_the_scrolled_paragraph ... FAILED
test app::editor::preview_scroll_tests::trackpad_scrolls_the_markdown_preview_and_marks_interaction ... FAILED
  表示する段落が変わっていない: Some(3) → Some(3)          （ホイール）
  トラックパッドで段落が変わっていない: Some(3) → Some(3)    （トラックパッド）
  スクロールした先にカーソルが移っていない: 0               （スクロール後にソースへ戻る）
```

原因の切り分け: 要素側に `.scrollable(true)` を足しただけの中間状態（GREEN の途中）では、ホイールの試験は通り、
トラックパッドの試験は「段落は変わるが `interacted` が立たない」、戻りの試験は「カーソルが 0 のまま」で失敗した。
つまり原因は 2 つあった（§3）。

## 3. 修正

1. `TextView::new(&st).scrollable(true).size_full()`（要素側にも指定。コメントで理由を残した）。
2. 「利用者がプレビューを動かしたか」の検出を、`div().on_scroll`（バブル段階）から、プレビューの上に
   重ねた `canvas` の描画の中で `window.on_mouse_event::<ScrollEvent>` を**キャプチャ段階**で登録する形に替えた
   （範囲内の位置のイベントだけ）。TextView の中の一覧がイベントを先に処理して止めるため、バブル段階では届かない。
   これで、スクロール後にソースへ戻ると、上端に見えている段落の位置へカーソルが移る。動かしていなければ元のカーソルのまま
   （S4c の保護を維持）。

## 4. 修正後の確認

- `cargo test -p teraclaw-app -j4 preview_scroll`（GPUI の試験）: 5 件すべて通過。
  - ホイール相当でスクロールし、上端の段落が変わる
  - トラックパッド相当（開始・移動 30 回・終了）でスクロールし、`interacted` が立つ
  - スクロール後にソースへ戻ると、カーソルがスクロール先（上端の段落の近く、1000 バイト超）へ移る
  - スクロールしないで往復するとカーソルは元のまま（0）
  - スクロール → ソース → プレビューの往復で先頭へ戻らない（位置が大きくずれない）
- 全体（実出力）: `cargo test` 235 件通過（ignored 1）、`cargo test -p teraclaw-app` 34 件通過（S4c の 29＋今回 5）＝計 269 件。
- clippy: 試験コードの `unwrap()` 8 件の警告が出ていたので、試験のモジュールに `#[allow(clippy::unwrap_used, clippy::expect_used)]`（リポジトリの他の試験と同じ流儀）を付けて解消。直した後、`cargo clippy --all-targets -- -D warnings` と `cargo clippy -p teraclaw-app --all-targets -- -D warnings` はどちらも警告 0、終了コード 0。
- リリース: `cargo build -p teraclaw-app --release -j 4` 成功（5 分 55 秒、約 35.0 MB）。
- リリースのデモ `python3 -I scripts/s4c_check.py flows`（隠れた窓、一時フォルダ、gateway なし）: 1 回目は負荷（load average 約 25）の下で `C6_on_window_change.saved_on_deactivate`・`C6_on_window_change.disk`・`E3_journal_safety.all_refused` の 3 項目が不合格（今回の変更と無関係な自動保存・記録の項目で、時間に依存すると推測）。同じ条件で再実行した 2 回目は `checks_failed=[]`、`all_ok=true`。D の Markdown は両方とも、プレビュー → ソースでカーソル 1054 → 1054（`cursor_kept_on_return`）。flows にはスクロールの注入が無いので、スクロール自体の確認は GPUI の試験で行った。

## 5. 依存・ロックの変更

- `crates/teraclaw-app/Cargo.toml` に `[dev-dependencies] gpui-kit = { version = "=0.13.0", features = ["test-support"] }` を追加。
  本番のビルド（リリース）の依存・機能は変わらない。
- `Cargo.lock` は試験の機能が引く `proptest` 等の追加で約 450 行増えた（**既存の版は変わっていない**。追加のみ）。
- 環境の注意: 初回の解決は、`~/.cargo/registry/index/*/.cache/bo/rs/borsh-derive` の索引キャッシュが古く
  （`borsh-derive` が 1.6.1 までしか無い）、`borsh 1.7+` が解決できず失敗した。そのキャッシュのファイルを
  退避（`~/.hermes/cache/scratch/borsh-derive.cache.bak`）して再取得させると解決した。

## 6. 制限・利用者に試してもらうこと

- 試験は GPUI の試験用の窓（本物のイベントの振り分けとヒット判定を通すが、OS のイベントや画面の描画は通らない）。
  前面の窓での実機のホイール・トラックパッドは未確認。利用者が確かめる手順:
  1. teraclaw を開き、長い `.md` を開いて ⌘⇧V（またはパスの行の「Preview」）
  2. ホイール・トラックパッドでスクロールできること、スクロールバーが出ること
  3. 途中で ⌘⇧V → ソースへ戻り、スクロールした辺りにカーソルがあること
- 隔離した実機相当の確認（リリースビルドを隠れた窓で動かす `scripts/s4c_check.py flows`）は PLAN §8.4 の結果の行を参照。
- キーボードでのスクロール（PageDown 等）はプレビューがフォーカスを取らないため従来どおり対象外。
