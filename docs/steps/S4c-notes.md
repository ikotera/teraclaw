# S4c の記録: テーマ・字体と行間・自動保存・Markdown のソース⇄プレビュー・木のファイル操作と ⌘Z・⌘P

対象の要望は R-024・R-028〜R-031（PLAN §8.2）。計画は [S4-plan.md](S4-plan.md) の §3.3・§6・§8・§9。⌘⇧F（プロジェクト内検索）は S4-plan §10 の 14 の推奨どおり後回し。

## 1. 作ったもの・変えたもの

コア（GUI・OS 非依存、単体テストあり）

- `crates/teraclaw-editor/src/theme.rs`（新規）: Zed 形式のテーマのファイル（`themes[]` の `name`・`appearance`・`style`）を読み、ライト・ダークの組を選ぶ。Kit の構文の色に無いキーの扱い（§3）と、その一覧（`fallback_changes`）。
- `config.rs`（新規）: 設定フォルダの `settings.json` の `editor` の節（`theme_file`・`theme`・`font_family`・`font_size`・`line_height`・`autosave`）。読めない値は既定に戻して警告を返し、起動は止めない。字の大きさは 6〜72、行間は 1.0〜3.0 に丸める。
- `autosave.rs`（新規）: 自動保存の型（`off`・`on_focus_change`（既定、Q20）・`on_window_change`・`after_delay`。Zed の設定と同じ書き方）と、保存してよいかの判定 `decide`。
- `markdown.rs`（新規）: プレビューとソースの位置の対応の補助（カーソルのある行・段落の先頭を候補にする）。
- `history.rs`・`save.rs`: 記録の種類 `auto_save` を追加。続けての自動保存を 1 件の記録にまとめる（最後の書き込みから 5 分以内、かつ最初の自動保存から 30 分以内。保存前の内容は最初の自動保存の前のまま）。
- `crates/teraclaw-files/src/ops.rs`（新規）: 木のファイル操作（新規ファイル・新規フォルダ・名前の変更・移動・ゴミ箱）を 計画 → 予定の記録（同期）→ 実行 → 完了の記録 → 取り消し で行う。記録は設定フォルダの `file-ops/journal.jsonl`。詳細は §3.1（親のレビューで直した）。
- `fuzzy.rs`（新規）: ⌘P のあいまい一致（部分列の一致にスコア。依存なし、日本語の名前も扱う）。
- `scan.rs`（新規）: ⌘P の候補の走査（`.gitignore` の対象・`.git` を除く。上限 50,000 件・3 秒）。
- `crates/teraclaw-mac`（新規クレート）: ゴミ箱（`NSFileManager.trashItemAtURL`、`objc2-foundation` の安全なバインディング、unsafe なし）。`teraclaw_files::ops::Trash` を実装する。OS 固有の処理をここに閉じ込める（R-019）。

GUI（`crates/teraclaw-app`）

- `app/editor_theme.rs`（新規）: テーマの組を Kit の `Theme` の `light_theme`・`dark_theme` の `highlight` に入れる。外観の切り替えは既存の `Theme::sync_system_appearance`／`Theme::change` に任せる。
- `app/editor.rs`: 字体・行間、自動保存（フォーカスが外れた・窓が裏に回った・編集が止まった）、Markdown のプレビュー（Kit の `TextView`）と ⌘⇧V・パスの行の「Preview／Source」のボタン、木のファイル操作に合わせたタブのパスの追従・削除。
- `app/files.rs`: 木の右クリックのメニューに New File・New Folder・Rename・Move to Trash。キー（下記）。名前の入力欄は行の中に出す。行のドラッグで移動。保存していない変更のあるファイルはゴミ箱に入れない。
- `app/file_finder.rs`（新規）: ⌘P の窓（中央上に出す。↑↓・Return・Esc。一致した文字を強調）。走査と一致はバックグラウンド。
- `app/workspace.rs`・`app/mod.rs`・`app/settings.rs`: 結線、アクションとキー、試験用の環境変数（§6）。

## 2. 画面と操作（文言はすべて英語）

| 操作 | キー・場所 |
|---|---|
| ファイルを名前で開く | ⌘P（Return で固定のタブとして開く、Esc で閉じる） |
| Markdown のソース ⇄ プレビュー | ⌘⇧V（エディタ）、パスの行の右端の「Preview」／「Source」 |
| 新規ファイル・新規フォルダ | 木で ⌘N・⌘⌥N、右クリック › New File／New Folder（選んだフォルダの中、ファイルを選んでいればその親） |
| 名前の変更 | 木で F2、右クリック › Rename（Return で確定、Esc で取り消し） |
| 移動 | 木の行をフォルダの行（またはファイルの行＝その親）へドラッグ。木の空いた所に落とすとタブのルートへ |
| ゴミ箱 | 木で ⌘⌫、右クリック › Move to Trash（確認の窓。フォルダは中の件数を出す） |
| 取り消し | 木で ⌘Z（最後の操作から順に） |

- テーマ・字体・行間・自動保存は設定ファイルだけで変える（画面での設定は S6）。変えたら再起動で反映。
- テーマのファイルが見つからないときは Kit の既定の色で開き、上の帯で知らせる（起動は止めない）。

## 3. テーマ（LightMATLAB・DarkMATLAB）

- 利用者の `../matlab-themes/zed/MATLAB.json` は 2 テーマ（各 142 キー、構文 48 キー）。Kit の構文の色のキーに無いのは 9 個（`function.builtin`・`function.call`・`function.method`・`function.method.call`・`function.special`・`module`・`namespace`・`type.builtin`・`variable.parameter`）。HANDOFF の「10 個」は数え違い。
- Kit は無いキーを親のキー（`a.b` の `a`）の色で塗り、親も無ければ地の文字色（`editor.foreground`）で塗る。そのため **LightMATLAB は見た目が変わらない**が、**DarkMATLAB は 3 キーで Zed と色が違う**（`function.builtin` #be8d64 → #a5ad77、`type.builtin` #8370be → #a5ad77、`variable.parameter` #ada793 → #7dbab7d1）。`module`・`namespace` は親が無いので Dark では地の文字色（#d5d5d5）になる（テーマの色は #c0817c・#b595bc）。単体テスト `users_matlab_json_if_present` で、この差の一覧を利用者のファイルから求めて確かめた。Kit の構文のキーを増やさない限り直せない（S6 で窓全体のテーマと一緒に再検討）。
- 外観の追従: Kit の `Theme::change` がモードごとの `ThemeConfig`（`highlight` を含む）を当て直すことを、アプリの中で外観を切り替えて確かめた（§4 の A。OS の外観は変えていない）。反対の外観のテーマが無いときに前の色が残らないよう、無い側にも Kit の既定の構文の色を明示して入れる。
- テーマを当てるのはエディタ（構文の色と地の色）だけ。窓全体の配色は Kit のまま（S6）。

## 3.1 ファイル操作の安全策（親のレビューで保留 → 直した）

初めの版は「実行の後に記録する」「確かめてから rename する間に同じ名前ができると上書きしうる」と `ops.rs` の冒頭に書いており、引き継ぎの安全の条件（計画 → 記録 → 実行、上書きしない）に反していた。次のように直した。

| 段 | いま | 失敗したとき |
|---|---|---|
| 予定の記録 | 実行の前に、種類・元・先・元の識別を `journal.jsonl` に 1 行足し、`fsync`（macOS は `F_FULLFSYNC`。ファイルやフォルダを新しく作ったときはフォルダも同期） | **ディスクを一切変えずに止める**（`OpError::Journal`）。記録の場所が無い（設定フォルダが分からない）ときも同じく断る |
| 実行 | 新規は `create_new`・`create_dir`。名前の変更・移動・取り消しでの戻し（ゴミ箱からの戻しを含む）・試験用のゴミ箱（`FolderTrash`）は `rename_noreplace`（macOS は `renameatx_np(RENAME_EXCL)`、Linux は `renameat2(RENAME_NOREPLACE)` を `rustix` の安全なバインディングで呼ぶ。unsafe は書かない）。移す先に何かあればカーネルが断る | 何も変えていなければ「失敗」を記録（`aborted`）。上書きしない rename を持たない OS・ファイルシステム（`ENOSYS`・`ENOTSUP`・`EINVAL`）は `OpError::Unsupported` で失敗し、普通の rename には戻さない。Windows 等はいまは常に失敗 |
| 完了の記録 | 実行の後の場所と識別を 1 行足して同期 | 変更は済んでいるが、**取り消しの列に積まず**、記録の上でも「途中で止まった」扱い（取り消さない）。画面に「記録できなかったので取り消せない」と出す |
| 取り消し | 記録を読み、その操作が「完了あり・取り消しの予定なし」のときだけ進む。実行の後に誰かが触っていないかを確かめ、取り消しの予定を記録して同期し、上書きしない操作で戻し、取り消しの完了を記録する | 予定を記録できなければ何もしない（列に戻すので、もう一度試せる）。戻す先に別の項目ができていればカーネルが断る（`Changed`、記録は「取り消しの失敗」で、もう一度試せる）。取り消しの完了を記録できなければ、戻すのは済んでいるが、記録の上で二度と取り消さない |
| 起動のとき | 予定だけで完了の無い操作・取り消し（途中で終了した）を探して知らせ、`abandoned` を足して取り消しの対象から外す | 記録を読めなければ知らせる |

- 新規ファイルの取り消しは、ファイルを同じフォルダの隠れた名前（`.teraclaw-undo-<id>`）へ上書きしない rename で移してから、移した物が空で同じ識別かを確かめて消す。違えば元の名前へ上書きしない rename で戻す。フォルダの取り消しは `remove_dir`（空でなければ OS が断る）。
- 大文字と小文字だけの名前の変更（区別しないボリューム）は、隠れた名前（`.teraclaw-rename-<id>`）を経由する 2 回の上書きしない rename。2 回目が失敗したら元へ戻し、戻せなければ場所を知らせる（`Stranded`）。
- 記録の行の種類: `intent`・`done`・`aborted`・`undo_intent`・`undone`・`undo_aborted`・`abandoned`。初めの版の `done` だけの行も読める（取り消せる）。
- 残る限界（推測を含む）: 新規の空のファイルを取り消すとき、隠れた名前へ移した後・消す前に、そのファイルを既に開いていたプロセスが書いた内容は失われうる。macOS のゴミ箱（`NSFileManager.trashItemAtURL`）の中の動きは OS に任せている（上書きしないことは OS の仕様として、確かめていない）。`fsync` の後の電源断の振る舞いは試していない。

決まった時点で競合・記録の失敗を起こす単体テスト（一時フォルダ。記録の窓口 `OpLog` を試験用に差し替え、決めた種類の行で失敗させる・決めた行を書いた直後に割り込む）:

- `rename_noreplace_refuses_existing_files_and_folders`: 既にあるファイル・空のフォルダ（普通の rename なら置き換わる）を置き換えない。
- `intent_record_failure_changes_nothing`: 予定を書けないと、新規ファイル・新規フォルダ・名前の変更・移動・ゴミ箱のどれもディスクを変えない（フォルダの中身の一覧が同じ、ゴミ箱のフォルダもできない）。
- `done_record_failure_is_never_undone`: 完了を書けなかった操作は取り消さない（ディスクも変えない）。起動時の一覧に出る。
- `stopped_after_intent_is_reported_and_never_undone`: 予定を書いて実行した後に止まった操作は、再起動の後に別の窓口で読んでも取り消さず、知らせて外した後も取り消さない。
- `undo_records_before_and_after`: 取り消しの予定を書けなければ戻さない。取り消しの完了を書けなければ、二度目は取り消さない。
- `rename_and_move_never_replace_an_item_created_in_the_gap`: 予定を書いた直後（実行の直前）に移す先に同じ名前のファイル・空のフォルダを作っても、上書きしない。
- `undo_never_replaces_an_item_created_in_the_gap`: 取り消しの予定を書いた直後に元の名前にファイルを作っても上書きしない（名前の変更・ゴミ箱からの戻し）。新規ファイルに書かれたら消さずに元の名前へ戻す。
- `folder_trash_never_replaces_items_in_the_trash`、`case_only_rename_and_its_undo`、`op_states_follow_the_record`。

## 4. テスト・clippy・ビルド・確認スクリプトの結果

### 単体テストと clippy（親のレビュー後、2026-12-10 15:1x に流し直した）

- `cargo test -j 4`（GUI を含まない既定の対象）: 235 passed・失敗 0・ignored 1（`teraclaw-mac` の `real_trash_round_trip`。本物のゴミ箱を使うため流していない）。内訳は editor 59・files 58 ほか。
- `cargo test -p teraclaw-app -j 4`: 29 passed・失敗 0。合計 264 件（S4b の 215 件から +49）。
- `cargo clippy --all-targets -j 4`・`cargo clippy -p teraclaw-app --all-targets -j 4`: 警告 0。
- `cargo fmt --all -- --check` は `crates/teraclaw-zeroclaw/tests/transcript_recordings.rs:338` だけで差が出る（S4c で触っていない既存の差。直していない）。S4c のファイルは `rustfmt --edition 2024` で整形済み。
- 途中で 1 回、`teraclaw-mac` の ignored の試験が古い API（`execute`）のままでコンパイルできず失敗した。`perform`・`undo(.., &journal)` に直して流し直した。

### リリースビルド

- `cargo build -p teraclaw-app --release -j 4`: 成功（初回 10 分 40 秒、ロードアベレージ 13〜30 のなか。親のレビュー後の再ビルドは 3 分 36 秒）。バイナリ 36,656,880 バイト（約 35.0 MB。S4b は 34.1 MB）。flows はこのビルドで流した。

### `python3 -I scripts/s4c_check.py flows`（2026-12-10 15:0x、親のレビュー後の作り直しで 4 回目の実行、ロードアベレージ 12.0）

一時フォルダの試験用プロジェクト・設定フォルダ・ゴミ箱（`TERACLAW_TRASH_DIR`）で、アプリを動かしてディスクと記録の結果を確かめる。合成の入力イベントは送らない。判定する項目は全件 ok（`all_ok: true`、落ちた項目 0）。

| 項目 | 確かめたこと | 結果 |
|---|---|---|
| A テーマ | LightMATLAB で起動（地 #ffffff・文字 #000000・コメント #2c7a2ca6・キーワード #0000ff）→ 3 秒後にダークへ切り替え → DarkMATLAB（地 #222220・文字 #d5d5d5・コメント #786b76・キーワード #60a0e4） | ok |
| A2 テーマのファイルなし | Kit の既定の色で開き、警告を出す | ok |
| B 字体・行間 | `Menlo`・16・1.8 → 行の高さ 29 px（16×1.8=28.8）。既定は 20 px | ok |
| C 自動保存（フォーカスが外れたら） | 1 回目の自動保存で書く → 2 回目は記録を増やさず 1 件にまとめる（`merged=true`、記録は `auto_save` 1 件）→ Revert Last Save で最初の自動保存の前に戻る。一時ファイルが残らない | ok |
| C2 外で書き換え | 自動保存は衝突として書かない（ディスクは外の内容のまま、記録なし） | ok |
| C3 読み取り専用 | 判定が `read_only` で保存しない。ディスクも記録も変わらない | ok |
| C4 `off` | 保存しない | ok |
| C5 `after_delay` 800 ms | フォーカスを外さずに保存される（きっかけは `Idle`） | ok |
| C6 `on_window_change` | 窓が裏に回ったときだけ保存し、フォーカスが外れただけでは保存しない | ok |
| D Markdown | 81 行目にカーソル → プレビュー（解析 3〜6 ms、カーソルの段落を見せる要求は受け付けられた）→ ソースへ。隠れた窓なので送りは済まず、プレビューの上端は先頭（`top_hit=Some(5)`、元の位置は見えていない）のままだが、利用者が動かしていないので **カーソルは 1054（81 行目）→ 1054 のまま**（`cursor_kept_on_return`）。ファイルは変わらない | ok |
| E ファイル操作 → ⌘Z | 新規ファイル → 名前の変更 → 移動 → 新規フォルダ → 開いているファイルの名前の変更 → ゴミ箱 の 6 操作と、6 回の ⌘Z で、各段階のディスクの状態が期待どおり。最後は最初と同じ状態、ゴミ箱は空。記録は `done` 6・`undone` 6。名前を変えた開いているファイルのタブは、取り消し後に元のパスへ戻った。木で消えたファイル（新規ファイルの取り消し・ゴミ箱）のタブは閉じずに、S4a の「外で削除された」の帯を出す | ok |
| E2 守り | 取り消しの前に元の名前に別のファイルができていたら取り消さない（両方のファイルが残る）。保存していない変更のあるファイルはゴミ箱に入れない。既にある名前には変えない | ok |
| E3 記録の安全 | 記録のフォルダを作れない設定（`file-ops` がファイル）で、新規ファイル・新規フォルダ・名前の変更・移動・ゴミ箱の 5 つがすべて `Journal` の失敗で断られ、プロジェクトの中身もゴミ箱も変わらない。予定だけの行（前回の途中で止まった操作）を置いて起動すると、知らせ（`fileop_unresolved count=1`）、`abandoned` を記録する | ok |
| F ⌘P | `.gitignore` の対象（`target/`・`*.log`）を除いた 6 件を走査（1.3 ms）。「gde」で `docs/guide.md` が先頭、開ける | ok |

初めの版の途中の 2 回の実行で落ちた項目と直したこと（親のレビューの前）:

- 自動保存（C・C2）: 裏の窓では GPUI がフォーカスの出来事を送らない（`gpui-pre` 0.3.16 の `window.rs` は、窓が前面でないとき `WindowFocusEvent` の前後の経路を空にする）。試験用の「フォーカスを外す」は、裏の窓では `on_focus_out` が呼ぶのと同じ自動保存の関数を直接呼ぶようにした。**前面の窓で実際にフォーカスを外したときの保存は確かめていない**（§9）。
- 字体（B）: 行の高さは描いた後に決まるため、読むのを 1.5 秒遅らせた。
- テーマ（A）: 高負荷で 1 回、切り替えの前に終了した。終了までの時間を延ばした。

### `python3 -I scripts/s4c_check.py shots docs/steps/S4c`

6 枚を撮って目で確かめた（窓だけ。一時フォルダのサンプル）。

- [s4c-light-matlab.png](S4c/s4c-light-matlab.png): LightMATLAB（コメント緑・キーワード青・文字列紫）。字 14・行間 1.6。
- [s4c-dark-after-switch.png](S4c/s4c-dark-after-switch.png): ライトで起動 → アプリの中でダークに切り替え → DarkMATLAB。窓の題名の帯は OS の外観のまま（OS の外観は変えていないため）。
- [s4c-light-markdown-preview.png](S4c/s4c-light-markdown-preview.png): プレビュー。パスの行の右端に「Source」。**41 行目にカーソルがあるのに先頭が出ている**（§5 の 1）。
- [s4c-dark-finder.png](S4c/s4c-dark-finder.png): ⌘P に「rs」→ `src/app.rs`・`src/main.rs`、一致した文字を青で強調、「2 of 6 files」。
- [s4c-light-rename-inline.png](S4c/s4c-light-rename-inline.png): 木の行の中の名前の入力欄。
- [s4c-narrow-820x560.png](S4c/s4c-narrow-820x560.png): 狭い窓・ダーク・日本語の Markdown のプレビュー。崩れなし。

## 5. 制限・未確認

> 追記（S4c.1）: プレビューがスクロールしない不具合の原因は、`TextView` の要素側に `scrollable(true)` が無く、状態の指定が描画のたびに上書きされていたこと。下の「隠れた窓では効かない」の説明の一部もこれが原因だった可能性がある（前面の窓では未確認）。詳細は [S4c1-notes](S4c1-notes.md)。

1. **プレビューを開いたときにカーソルの位置まで送る処理は、裏に隠れた窓では効かない**。Kit の `TextViewState::reveal_range` は数フレームかけて送り、1 秒で打ち切る。GPUI は隠れた窓で表示の同期（display link）を止める（`gpui-pre-macos` 0.3.16 の `window_did_change_occlusion_state`）ため、試験の窓（他の窓の裏）では送られずに先頭のまま。要求が受け付けられたこと（`ok=true`）と、対応する描画の位置（`841..851`）が取れたことまでは確かめた。前面の窓での動きは未確認（§9）。
   - 初めの版は、ソースへ戻るときにプレビューの上端から位置を引いていたため、送りが済んでいないと **カーソルが先頭へ飛んだ**（親のレビューで指摘）。直した後は、利用者がプレビューを動かしていない（スクロール・クリックが無い）ときと、元のカーソルの位置がまだプレビューに見えているときは、元のカーソルのまま戻す（`teraclaw_editor::markdown::cursor_after_preview`、単体テストあり）。flows の D で、81 行目のカーソルが戻った後も 81 行目（オフセット 1054）であることを確かめる。
   - 利用者がスクロールした後に上端の段落へカーソルを置く側は、隠れた窓では描き直しが来ないため、アプリを動かしての確認はしていない（判定の関数の単体テストだけ）。スクロールは `on_scroll`、クリックは `capture_any_mouse_down` で拾う。キーでのスクロールは拾わない（プレビューはフォーカスを取らない）。
2. プレビューでの編集は無い（S4-plan §9 の判断どおり。WISHLIST の「理想」は未対応）。
3. ゴミ箱の確認の窓（OS の窓）と、実際の macOS のゴミ箱（`NSFileManager`）は、試験では使っていない（`TERACLAW_TRASH_DIR` の代わりのフォルダ）。`teraclaw-mac` の本物のゴミ箱との往復の試験（`real_trash_round_trip`）は `#[ignore]` にしてあり、流していない（利用者のゴミ箱を汚さないため）。
4. 移動・名前の変更は同じボリュームの中の上書きしない rename だけ（別のボリュームへは断る）。上書きしない rename を持たないファイルシステム（一部のネットワークのボリューム等）では、名前の変更・移動・取り消しが失敗する（§3.1。どのボリュームが当たるかは確かめていない）。
5. ドラッグでの移動、F2・⌘N・⌘⌥N・⌘⌫・⌘Z のキー、右クリックのメニュー、⌘P の ↑↓・Esc、⌘⇧V のキーは、合成イベントを送らないため確かめていない（§9）。試験は同じ関数を環境変数から呼んで確かめた。
6. テーマ・字体・行間・自動保存の設定は再起動で反映（読み直しは S6）。
7. DarkMATLAB の 3 キーと `module`・`namespace` の色の差（§3）。
8. ⌘P は開くたびに走査する（常駐の索引を持たない方針）。3 つのフォルダ・2,563 件で 266 ms（§6）。5 万件を超えるフォルダでは打ち切って、その旨を出す。

## 6. 計測（リリース、窓は裏。`python3 -I scripts/s4c_check.py measure`、2026-12-10 午後、ロードアベレージ 8.7 → 7.7。⌘P の有無の比較は別の 2 回の起動で 10.6〜11.2）

条件: デモ（一覧 3,030 件）＋木（3 つのフォルダのタブ: 試験用・teraclaw・zeroclaw。読むだけ）＋エディタのタブ 3 つ（Markdown のプレビューを含む）＋⌘P の窓。

| 項目 | 結果 | 上限・比較 |
|---|---|---|
| メモリ（Physical footprint） | 77.9〜79.0 MB（ピーク 79.2）。⌘P なしの構成では 87.7 MB（ピーク 100.6） | 400 MB 内。S4b 93.8 MB |
| 無操作時の CPU（10 秒） | ⌘P なし 0.03 秒。⌘P の窓を開いたまま 0.08〜0.14 秒 | 0.1 秒未満。⌘P の窓を開いたままだと、入力欄のカーソルの点滅で上限を少し超える（§12 の S3 の気づきと同じ原因と見ている。推測）。⌘P は開いている間だけ |
| ⌘P の走査 | 3 フォルダ・2,563 件、266 ms（バックグラウンド） | — |
| ⌘P の一致 | 2,563 件から 6 文字、3.3 ms（バックグラウンド） | — |
| Markdown の解析 | 127 行・1.7 KB で 5〜6 ms | — |
| バイナリ | 34.9 MB | 50 MB 以下 |

前面の窓での計測は未実施。

## 7. 環境変数（確認用。`app/settings.rs` に一覧）

`TERACLAW_UI_APPEARANCE_SWITCH`（`_AFTER`）・`TERACLAW_UI_EDITOR_BLUR_AFTER`・`TERACLAW_UI_EDITOR_DEACTIVATE_AFTER`・`TERACLAW_UI_EDITOR_TYPE`（`_AFTER`・`_EVERY`）・`TERACLAW_UI_MD_TOGGLE_AFTER`・`TERACLAW_UI_FILES_OPS`（`_AFTER`・`_EVERY`。`new_file:`・`new_folder:`・`rename:パス=新しい名前`・`move:パス>フォルダ`・`trash:`・`undo`・`rename_open:`）・`TERACLAW_UI_FINDER_QUERY`（`_AFTER`・`_OPEN`）・`TERACLAW_TRASH_DIR`。

## 8. 流用したもの・足した依存

- file-classifier（MIT、R-041）: `fc-mac` の `move_to_trash` の考え方（`NSFileManager.trashItemAtURL`）、`fc-core` の記録（journal）の形と「実行後の識別を確かめてから戻す」考え方。GPUI の版が違うので画面の部品は写していない。
- 依存: 新しいクレート `teraclaw-mac`（ワークスペース内）。`teraclaw-files` に `rustix` 1.1.6（`fs`。macOS・Linux だけ。`Cargo.lock` に既にある版で、gpui 等が使っている。上書きしない rename の安全なバインディング）。`objc2-foundation` 0.3 は gpui が既に依存している版で、機能を足しただけ（`Cargo.lock` に増えたのはワークスペース内の `teraclaw-mac` だけで、外部のパッケージは増えていない）。`teraclaw-files` に `serde`・`serde_json`（ワークスペースの既存の版）。`nucleo-matcher`（MPL-2.0）は使わず、あいまい一致は自前にした。

## 9. 利用者に試してもらう項目（合成イベントを送らないため、確かめていないもの）

1. `~/.config/teraclaw/themes/` に `MATLAB.json` を置く（または `settings.json` の `editor.theme_file` に `~/Github/matlab-themes/zed/MATLAB.json` を書く）→ 再起動 → 構文の色が LightMATLAB／DarkMATLAB になること。システム設定で外観を切り替えると色が追従すること。**置かないと、起動のたびに「Theme "LightMATLAB" (light) was not found…」の帯が出る**。
2. 編集してから木やチャットを押す → 保存されること（タブの ● が消える）。⌘Z（エディタ）の取り消しの単位が変わらないこと。File › Revert Last Save… で自動保存の前に戻せること。
3. Markdown のファイルで ⌘⇧V → カーソルのあった段落がプレビューに見えていること（§5 の 1。前面の窓で）。プレビューをスクロールしてから ⌘⇧V → その辺りのソースに戻ること。
4. 木で ⌘N・⌘⌥N・F2・⌘⌫・ドラッグでの移動・⌘Z。**試すのは壊れても困らないフォルダで**（ゴミ箱は本物の macOS のゴミ箱に入る。⌘Z で戻せる）。
5. ⌘P → 打つ → ↑↓ → Return で開く、Esc・外を押すと閉じること。

## 10. 計画書から変えた点と理由

- ⌘⇧F（プロジェクト内検索）は入れていない（S4-plan §10 の 14 の推奨どおり、後回し）。
- 自動保存の続けての保存を 1 件の記録にまとめた（5 分・30 分）。そのまま記録すると、フォーカスを外すたびに 1 版増え、1 ファイル 20 版の上限で古い手動の保存の記録が押し出されるため。
- ⌘P の走査に上限（5 万件・3 秒）を設けた。常駐の索引は持たない（Q10 と同じ方針）。

## 11. 残した作業

- §5 の 1（前面の窓でのプレビューの位置）の確認。必要なら、表示のブロックを直接選んでスクロールする方式に替える（Kit の公開の API にブロックの番号を引く手段が無いため、今回は見送り）。
- テーマの 9 キー（§3）の扱い、設定の読み直しと画面での設定（S6）。
- 前面の窓での無操作時の CPU の計測。
- PLAN §7.3 の要望の状態の整合（HANDOFF の方針どおり S4e の完了時にまとめて）。

## 12. 気づき（他のプロジェクトにも役立つもの）

- GPUI は、窓が前面でないとフォーカスの出来事（`on_focus_out` 等）を送らず、窓が他の窓に隠れていると表示の同期を止める。裏の窓での自動の確認では、フォーカスに頼る処理と数フレームかかる処理（スクロールで送る等）は動かない。確認の方法を決める前に、どちらに当たるかを調べる。
- Zed のテーマを別の部品の集まりに移すときは、移し先に無い構文のキーを数え、親のキーで代用したときの色の差を一覧にしておく（Light は差が無くても Dark だけ差が出ることがある）。
