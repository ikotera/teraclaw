# S4a の記録: F の Files と D のエディタ（安全な保存）

計画書 `docs/steps/S4-plan.md` §3.1 の実装の記録。2026-12-09。版は上げていない（指揮役が v0.6.0 に上げる前提）。

## 1. 作ったもの・変えたもの

| ファイル | 内容 |
|---|---|
| `crates/teraclaw-files/`（新規。標準ライブラリだけ。GUI・OS 非依存） | `listing.rs`（フォルダの中身の一覧。1 回の走査、リンクはたどらない、フォルダを先に自然順、隠し項目と `.gitignore` の印、常に出さない名前）、`ignore.rs`（`.gitignore` の判定。入れ子の `.gitignore`、`/` の固定、`**`、文字クラス、`!` の否定）、`tree.rs`（遅延読み込みの木の状態。展開・折りたたみ・選択・↑↓←→・読み込み中の印・復元）、`folders.rs`（フォルダのタブの管理、木の復元、表示名、相対パス） |
| `crates/teraclaw-editor/`（新規。serde・serde_json・sha2） | `document.rs`（読み込みの判定、改行・BOM・末尾の改行、基準（大きさ・更新時刻・SHA-256）、ディスクとの比較、権限とロックの判定）、`save.rs`（安全な保存・衝突・取り消し）、`history.rs`（保存の記録。`index.jsonl`＋`blobs/`、上限で古いものから消す）、`language.rs`（拡張子から Kit の言語名） |
| `crates/teraclaw-app/src/app/files.rs`（新規） | F の Files パネル（フォルダのタブ、`uniform_list` の木、右クリック、キー操作、Git のタブは空の表示） |
| `crates/teraclaw-app/src/app/editor.rs`（新規） | D のエディタ（仮／固定のタブ、変更ありの印、保存、衝突の帯、外の変更の検出、閉じるときの確認、読み取り専用・開けない理由の表示、G の状態） |
| `crates/teraclaw-app/src/app/workspace.rs` | F・D の区画への組み込み、アクション、窓が前面に戻ったときの外の変更の確認、終了時の未保存の確認、環境変数での初期状態・自動操作、ui-state への保存 |
| `crates/teraclaw-app/src/app/{mod,settings,chrome}.rs` | アクション・キー・メニュー、環境変数（下の §6）、G の右側（行・桁・改行・言語）。D・E・F の空のタブの帯（`chrome::tab_bar`）は使わなくなったので消した |
| `crates/teraclaw-app/src/measure.rs` | `TERACLAW_MEASURE_EDITOR_LINES` で S0 のエディタの計測の行数を変えられるようにした |
| `crates/teraclaw-core/src/ui_state.rs` | `files`（フォルダ・展開・選択・隠し項目の表示）と `editor`（タブ・仮か・選んでいるタブ）。古い形式も読める |
| `Cargo.toml`・`crates/teraclaw-app/Cargo.toml`・`Cargo.lock` | 2 クレートを `members`・`default-members` に追加。Kit の言語の機能を追加 |
| `scripts/s4a_sample_project.py`（新規） | 一時フォルダにサンプルのプロジェクトを作る |
| `scripts/s4a_check.py`（新規） | 保存の流れの確認（`flows`）・撮影（`shots`）・計測（`measure`） |
| `docs/steps/S4a/*.png` | 代表の画面 4 枚 |

## 2. 画面と操作

- **F（Files）**: 上の帯に「Files / Git」の切り替え、右に隠し項目の切り替え（目のアイコン）と「＋」（OS のフォルダ選択。プロジェクトに紐付かないフォルダも開ける。R-024）。その下にフォルダのタブ（× で閉じる）。木は見えている行だけ描き（`uniform_list`）、フォルダを開いたときだけ裏のスレッドでその 1 階層を読む（読み込み中は「Loading…」の行）。`.git` 等は出さず、隠し項目と `.gitignore` の対象は既定で薄く表示し、切り替えで出さない。リンクは斜体（フォルダへのリンクも開かない。Zed と同じく、たどらない）。
  - クリック: 選択し、ファイルなら**仮のタブ**で開く。ダブルクリック: 固定のタブ。↑↓で移動、→で開く・子へ、←で閉じる・親へ、Return でファイルを固定のタブで開く。
  - 右クリック: Reveal in Finder（Windows は Show in Explorer、Linux は Show in File Manager の文言。`cfg` で閉じ込めた）、Copy Path、Copy Relative Path。キー: ⌥⌘C、⌥⇧⌘C、⌥⌘R（木にフォーカスがあるとき）。
  - B の会話の右クリックに「Show Project Folder in Files」を足した（そのプロジェクトのフォルダをタブとして開いて選ぶ）。
  - Git のタブは「Coming in a later version」の表示のまま（S4b）。
- **D（エディタ）**: タブの帯（仮のタブは斜体、変更ありは ● 、× で閉じる。変更ありで閉じると Save / Don’t Save / Cancel）。その下にパス（フォルダ名 / 相対パス）と、必要なときだけ帯（読み取り専用の理由、外で変わった、衝突、保存の失敗）。本体は Kit の `Editor`（行番号、tree-sitter の色分け、検索）。開けないファイルはタブを開いたうえで理由を出す（「Cannot open this file. …」）。
  - 衝突の帯: 「This file changed on disk since you opened it. Saving now would discard those changes.」＋ Reload（ディスクの内容で読み直す。編集は捨てる）/ Overwrite（自分の内容で上書き。上書きされる外の内容は記録に残す）/ Cancel。消されていたときは文言が「deleted」になる。
  - 編集していないタブ: 外で変わっていたら静かに読み直す。編集中のタブ: 帯で知らせるだけで捨てない（「Reload」で選べる）。調べるのは、保存の時・タブを選んだ時・窓が前面に戻った時（常時の監視は S4b）。
- **G**: 右端に `Ln 行, Col 桁`、改行（LF / CRLF / Mixed）、言語、読み取り専用なら「Read-only」、版。
- **メニュー**: File に Open Folder…（⌘O）、Save（⌘S）、Revert Last Save…（確認のダイアログの後に戻す）、Close Tab（⌘W）。View に Toggle Hidden and Ignored Files。
- **⌘W**: フォーカスがエディタにあればエディタのタブ、木にあればフォルダのタブを閉じ、それ以外は従来どおりチャットのタブを閉じる。
- **終了・窓を閉じる**: 未保存のタブがあれば「Save All / Don’t Save / Cancel」を先に出し、そのあと従来の承認待ちの確認に進む。
- **復元**: 開いているフォルダのタブ・展開・選択・隠し項目の表示と、エディタのタブ（仮か・選んでいるタブ）を ui-state に保存して次の起動で戻す。**未保存の内容は保存しない**（計画書に復元の定めが無いため。終了時に確認を出す）。

## 3. 安全な保存の仕組み（`teraclaw-editor`）

1. **開くとき**（`document::decode`、裏のスレッド）: 20 MB を超えたら開かない、先頭 8,000 バイトに NUL があればバイナリとして開かない、UTF-8 でなければ開かない（理由を出す。化けた文字のまま保存しない）。改行（LF / CRLF / 混在）・BOM・末尾の改行を覚える。CRLF 一色なら LF にしてエディタに渡し、保存で CRLF に戻す。混在は手を加えずに渡す。5 万行を超えるか、書き込みの権限が無いか、ロック（uchg 等）されていれば読み取り専用。基準（大きさ・更新時刻・SHA-256）を持つ。
2. **保存の直前**（`save::save`）: いまのディスクを基準と比べる。更新時刻が同じで大きさも同じなら同じとみなし、違えば内容のハッシュで比べる（時刻だけ変わったものは衝突にしない）。変わっていれば**書かずに** `SaveError::Conflict`（消されていたら `deleted: true`）。
3. **記録**: 書く前に、保存前のディスクの内容を `設定フォルダ/history/blobs/` に一時名で置き、書けたら `index.jsonl` に 1 行足して確定する（書けなかったら消す）。Overwrite のときも直前のディスクの内容が残る。1 ファイル 20 版・合計 200 MB を超えたら古いものから消す。索引に無い blob は 1 時間後に消す。**プロジェクトのフォルダには何も作らない**（一時ファイルは除く。下）。
4. **書き込み**: 同じフォルダに呼び出しごとに違う名前の一時ファイル（`.名前.teraclaw-<pid>-<時刻>-<連番>.tmp`）を作って書き、fsync → 元の mode を付ける → rename → フォルダを fsync。シンボリックリンクはリンク先を書き換え、リンクはそのまま。失敗したら一時ファイルを消し、元のファイルは変えない。rename のため、ハードリンク・拡張属性・所有者は引き継がない（mode のみ）。
5. **取り消し**（`save::revert_last`）: 最後の記録の内容に戻す。戻す前に、ディスクがその保存の直後の内容のままかを調べ、違えば衝突として止める。戻すのも 1 回の保存として記録する（戻しの戻しができる）。

### 単体テスト（`teraclaw-editor` 28 件・`teraclaw-files` 20 件。すべて一時フォルダ）

| 場合 | テスト |
|---|---|
| 保存・記録・取り消し | `saves_records_and_reverts`、`revert_checks_for_changes_after_our_save` |
| 外の変更 | `external_change_is_a_conflict_and_nothing_is_written`、`deleted_file_is_a_conflict`、`same_content_with_new_mtime_is_not_a_conflict`、`check_disk_detects_changes_and_deletion` |
| 権限・ロック・親が無い | `permissions_are_kept_and_read_only_is_refused`、`locked_file_is_refused`（chflags uchg。macOS のみ）、`missing_parent_is_an_error` |
| symlink | `symlink_target_is_written_and_link_is_kept` |
| 途中の失敗 | `failure_midway_leaves_the_original`（一時ファイルの書き込み後・rename の前などに失敗を入れ、元のファイルと記録が変わらないこと） |
| 改行・BOM・末尾の改行 | `line_endings_are_detected`、`crlf_round_trips_and_typed_newlines_follow_the_file`、`lf_and_mixed_are_kept_as_is`、`trailing_newline_is_preserved_either_way`、`bom_is_removed_for_editing_and_restored`、`line_endings_survive_a_save_round_trip` |
| 日本語の名前（NFC/NFD） | `japanese_nfc_and_nfd_names_are_kept`、`japanese_names_sort_and_survive` |
| 記録の上限 | `keeps_twenty_versions_per_file`、`total_size_limit_drops_oldest_across_files`、`history_limit_applies_through_saves`、`discard_removes_the_staged_blob` |
| 開く判定 | `many_lines_open_read_only`、`baseline_compares_content_not_time` ほか |
| 木 | `expand_and_collapse`、`late_children_for_collapsed_row_are_ignored`、`arrow_keys_like_zed`、`restore_keeps_expansion_and_selection`、`collapse_drops_hidden_selection` ほか |
| 一覧・ignore | `lists_dirs_first_in_natural_order_with_flags`、`children_of_ignored_folder_are_ignored`、`symlinks_are_not_followed_as_folders`、`nested_gitignore_applies_below_its_folder` ほか |

### アプリでの確認（`python3 scripts/s4a_check.py flows`。一時フォルダ、デモ、合成イベントなし）

環境変数でアプリ自身に操作させ（§6）、ディスクと記録を調べた。13 項目すべて合格。

| 場合 | 結果 |
|---|---|
| A: CRLF のファイルに改行を含む文字を入れて保存 | CRLF にそろって保存、記録 1 件（保存前の内容と一致）、フォルダに一時ファイルが残らない |
| B: LF のファイルで Kit の Enter のアクション → 保存 | 改行が 1 つ増え、CR は無い（**打った改行は LF**） |
| C: CRLF のファイルで Enter → 保存 | すべて CRLF |
| D: 開いた後に外で書き換え → 保存 | 衝突で止まり、ディスクは外の内容のまま、記録 0 件 |
| E: 衝突 → Overwrite | 自分の内容が書かれ、記録（kind=overwrite）に外の内容が残る |
| F: 保存 → Revert Last Save | 元の内容に戻り、記録は save と revert の 2 件、エディタも読み直す |
| G: 編集していないタブを外で書き換え → 前面に戻る相当の確認 | 静かに読み直す、記録なし |
| H: 編集中のタブを外で書き換え → 確認 | 読み直さず（編集を捨てない）、知らせるだけ |
| I: NFD の名前のファイルを保存 | 同じ NFD の名前の 1 つだけ（NFC の複製ができない） |
| J: 読み取り専用のファイル | 保存を断り、中身は変わらない |
| K: symlink を開いて保存 | リンクはリンクのまま、リンク先が変わる |
| L: バイナリ・UTF-8 でない・20 MB 超 | どれも開かずに理由を出す |
| M: フォルダ・展開・タブの復元 | 2 回目の起動で 2 つのタブを開き直す |

## 4. テスト・clippy・ビルドの結果

```
cargo test -j 4
test result: ok. 66 passed; 0 failed; …   （teraclaw-core）
test result: ok. 28 passed; 0 failed; …   （teraclaw-editor）
test result: ok. 20 passed; 0 failed; …   （teraclaw-files）
（ほか teraclaw-zeroclaw・cli・結合テストもすべて ok）
cargo test -p teraclaw-app -j 4
test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.66s
cargo clippy --all-targets -j 4                 → 警告 0（Finished `dev` profile …）
cargo clippy -p teraclaw-app --all-targets -j 4 → 警告 0（Finished `dev` profile …）
cargo build -p teraclaw-app --release -j 4      → Finished `release` profile [optimized] target(s) in 4m 33s（言語を足したとき）
```

`cargo fmt --check` の差分は、この作業の前からある `crates/teraclaw-zeroclaw/tests/transcript_recordings.rs` の 1 か所だけ（触っていない）。

## 5. 計測（リリース。デモ。裏の窓。Mac の負荷が高い中での値: load average 8〜25）

| 項目 | 値 | 上限（PLAN §11.1） | 合否 |
|---|---|---|---|
| メモリ: 一覧 3,000 件＋チャットのタブ 3＋木（サンプル・teraclaw・zeroclaw の 3 フォルダ、一部展開）＋エディタのタブ 5（うち 1 万行 1） | 103 MB（ピーク 110 MB）。比較: フォルダ・タブ無しで 92 MB | 400 MB | 合格 |
| 無操作時の CPU（上の状態、裏、10 秒） | 0.00 秒 | 0.1 秒未満 | 合格 |
| 1 万行のファイルを開く時間（読み込み＋判定、裏のスレッド） | 35〜65 ms。開く指示から最初の描画まで 61〜89 ms | ― | ― |
| 5 万行を開く | 14〜34 ms、最初の描画まで 30〜70 ms、メモリ 140 MB | ― | ― |
| 20 万行を開く（読み取り専用で開く） | 43〜61 ms、最初の描画まで 79〜83 ms、メモリ 370 MB | ― | ― |
| スクロール（S0 の計測画面、`TERACLAW_MEASURE_EDITOR_LINES`、15 秒の自動スクロール） | 1 万行: 処理 平均 2.1 ms・p99 6.0 ms。5 万行: 3.1 ms・8.6 ms。20 万行: 3.9 ms・11.5 ms（最大 124 ms が 1 回）。メモリ 1 万行 90 MB・5 万行 127 MB・20 万行 282 MB | 16.7 ms | 合格 |
| バイナリの大きさ | 32.8 MB（34,378,752 バイト）。v0.5.3 は 25.8 MB（27,052,864） | 50 MB の目安 | 合格 |

- フレームの間隔の平均が 33 ms なのは、裏の窓で描画が 30 fps に絞られるため（S0 と同じ）。処理時間（work）で判断した。
- 前面での計測と、Rust 以外の言語を有効にした状態での 1 万行の色分けの時間は測っていない。
- **行数の上限**: Kit の doc の「約 5 万行」に従い、**50,000 行を超えるファイルは読み取り専用で開く**（実測では 20 万行も開ける・スクロールできるが、20 万行で 370 MB とメモリの上限に近く、編集の性能は測っていないため）。
- **バイナリの増分**（言語ごと。ビルドの中間の静的ライブラリの大きさで、リンク後の増分の目安［推測。リンク時に削られる分がある］）: teraclaw-files・teraclaw-editor と Rust の色分けまでで +0.88 MB、言語 12 を足して +6.45 MB。内訳の上位は TypeScript＋TSX 2.9 MB、Bash 1.4 MB、Markdown 0.8 MB、Python 0.47 MB、JavaScript 0.38 MB、YAML 0.2 MB、Make 0.16 MB、CSS 0.13 MB、TOML・HTML・Diff は各 0.03 MB 以下。50 MB の目安に余裕があるので全部入れた。

## 6. 環境変数（確認用。`app/settings.rs` に一覧）

- `TERACLAW_UI_FILES_OPEN=フォルダ,…`、`_ACTIVE=番号`、`_EXPAND=相対パス,…`、`_SELECT=相対パス`、`_HIDE=1`、`_MODE=git`、`TERACLAW_UI_RESTORE_FILES=0`
- `TERACLAW_UI_EDITOR_OPEN=パス,…`（相対なら最初のフォルダから）、`_PREVIEW=パス`（仮のタブ）、`_ACTIVE=番号`、`_CURSOR=行:桁`、`_INSERT=文字列`（`\n` で改行）
- 自動操作（秒）: `TERACLAW_UI_EDITOR_ENTER_AFTER`（Kit の Enter のアクション。OS の合成イベントではない）、`_SAVE_AFTER`、`_RESOLVE=reload|overwrite|cancel` と `_RESOLVE_AFTER`、`_REVERT_AFTER`、`_CHECK_AFTER`（前面に戻ったときと同じ確認）、`_CLOSE_AFTER`
- `TERACLAW_EDITOR_LOG=1`: `editor_open`・`editor_save`・`editor_check`・`editor_reload`・`editor_revert` を標準出力に出す（`s4a_check.py` が読む）

## 7. file-classifier から流用したもの（R-041。MIT、利用者のリポジトリ。読むだけ）

各ファイルの先頭に出自を書いた。

| 元 | 先 | 変えたところ |
|---|---|---|
| `fc-app/src/tree.rs` | `teraclaw-files/src/tree.rs` | タグを除いた。読み込み中の印、←→ を Zed 流（閉じる → 親へ）、複数選択を外して単一選択に（S4c で戻す） |
| `fc-core/src/listing.rs` | `teraclaw-files/src/listing.rs` | タグを除いた。隠し項目・ignore の印、常に出さない名前、自然順の比較 |
| `fc-core/src/journal.rs`（考え方） | `teraclaw-editor/src/history.rs` | JSON Lines の索引＋本文に。上限で古いものから消す |
| `fc-app/src/workspace.rs` の `render_rows`（参考） | `teraclaw-app/src/app/files.rs` | 行の描き方を参考に書き直した |
| `fsutil.rs` の一時ファイル → rename の型（参考） | `teraclaw-editor/src/save.rs` | 衝突の判定・記録・mode・リンク・fsync を足した |

## 8. 足した依存

| 依存 | 版 | ライセンス | 増分 |
|---|---|---|---|
| sha2 | 0.10（Cargo.lock に既にあった版） | MIT / Apache-2.0 | 小（上の +0.88 MB に含む） |
| serde・serde_json | 既存と同じ | MIT / Apache-2.0 | ― |
| Kit の機能 `tree-sitter-{python,javascript,typescript,tsx,toml,yaml,markdown,bash,html,css,diff,make}` | tree-sitter-python 0.23.6、-javascript 0.23.1、-typescript 0.23.2、-toml-ng 0.7.0、-yaml 0.7.2、-md 0.5.4、-bash 0.23.3、-html 0.23.2、-css 0.23.2、-diff 0.1.0、-make 1.1.1 | すべて MIT | 計 +6.45 MB（§5） |

- JSON は Kit の基本に入っている（機能を足さなくても色分けされる）。
- `tree-sitter-sql` は入れられなかった: `cc ~1.2.1` を求め、gpui-pre（embed-resource）が使う `cc 1.13.0` と両立しない。
- ローカルの crates.io の索引の控えが古く `tree-sitter-md 0.5.4` が見えなかったため、`~/.cargo/registry/index/…/.cache/tr/ee/tree-sitter-md` の控えを 1 つ消して取り直した（キャッシュの再取得。中身は変わらない）。

## 9. 利用者に試してもらう項目（合成イベントを送らないため、確かめていないもの）

1. ⌘O または F の「＋」でフォルダを選ぶ（OS のダイアログ）。プロジェクトに紐付かないフォルダも開けること。
2. 木: クリックで仮のタブ（斜体）が置き換わること、ダブルクリックで固定になること、↑↓←→ と Return、右クリックの 3 項目（Reveal in Finder で Finder が開く、Copy Path・Copy Relative Path の中身）。
3. 仮のタブで文字を打つと固定になること。日本語入力（変換中の表示、確定、⌘Z）。
4. ⌘S で保存（一時フォルダか、壊れても困らないファイルで）。● が消えること。
5. 開いたファイルを別のアプリ（Zed 等）で書き換えてから ⌘S → 衝突の帯 → Reload / Overwrite / Cancel。Overwrite の後、File > Revert Last Save… で戻ること。
6. 別のアプリで書き換えてから teraclaw の窓に戻る: 編集していなければ静かに読み直す、編集中なら帯で知らせること。
7. 変更ありのタブを ⌘W / × で閉じる → Save / Don’t Save / Cancel。変更ありのまま ⌘Q → Save All / Don’t Save / Cancel。
8. ⌘W がフォーカスのある区画（エディタ・木・チャット）のタブを閉じること。
9. B の会話の右クリック > Show Project Folder in Files。
10. 再起動でフォルダのタブ・展開・エディタのタブが戻ること。

## 10. 計画書から変えた点と理由

- **UTF-8 でないファイルは「読み取り専用で開く」→「開かずに理由を出す」**: 依頼の指示（「UTF-8 でない・バイナリ・大きすぎるファイルは開かずに理由を出す」）に従った。化けた文字の表示も避けられる。文字コードの変換は S4 以降で検討。
- **衝突の選択肢の「差分を見る」**は入れていない（Reload / Overwrite / Cancel のみ）。差分の表示は S4b（Kit の差分）で足す。
- **型番選択**（木で名前を打って飛ぶ）は入れていない。
- **C のタブの帯の共通化**はしていない（エディタは自前で描いた。見た目は C に合わせた）。
- **木は単一選択**（file-classifier の複数選択は外した。複数の操作は S4c で使うときに戻す）。
- 保存の記録の場所は `設定フォルダ/history/`（計画書どおり）。一時ファイルだけは rename のために同じフォルダに一瞬作る（失敗時も消す）。

## 11. 決めきれなかった点

- 行数の上限 50,000 は維持したが、実測では 20 万行でもスクロールの処理は p99 11.5 ms だった。編集（打鍵・貼り付け・Undo）の性能を測ってから上げるか決めたい。
- CRLF と LF の混在のファイルで新しく打った改行は LF になる（混在のまま保存）。混在を 1 つにそろえる操作は用意していない。
- ハードリンク・拡張属性（Finder のタグ等）・所有者は rename で失われる。書き換えの方式（その場で書く）を選べるようにするかは未定。

## 12. 残した作業

- 前面での計測、Rust 以外の言語での 1 万行の色分けの時間。
- 衝突のときの差分の表示（S4b）、ファイルの常時の監視（S4b）、ファイル操作（S4c）。
- 未保存の内容の復元（今回は行わない。終了時に確認を出す）。

## 13. 気づき（他のプロジェクトにも役立つもの）

- GPUI Kit のエディタは CRLF を保つが、打った改行は LF。保存のたびに開いたときの改行にそろえる処理と、その試験が要る。
- 合成の入力イベントを使わずに編集の流れを確かめるには、アプリの中のタイマーで Kit のアクション（`Enter` 等）を `window.dispatch_action` で送り、結果をディスクで調べるのが確実（裏の窓でも動く）。
- 保存の衝突の判定は「時刻と大きさが同じなら同じ、違えばハッシュで比べる」にすると、`touch` だけの変更で利用者を止めずに済む。
- `cargo` のローカルの索引の控えが古いと、新しい版を「見つからない」と言う。`.cache` の該当ファイルを消すと取り直す。
- tree-sitter の文法は TypeScript（＋TSX）と Bash が大きい（合計 4.3 MB）。言語を足す前に中間の `.a` の大きさで見積もれる。
