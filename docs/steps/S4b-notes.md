# S4b の記録: F の Git・D の差分のタブ・塊ごとの取り消し・範囲を絞ったファイルの監視

計画書 `docs/steps/S4-plan.md` §3.2 の実装の記録。2026-12-10。版は上げていない（指揮役が v0.7.0 に上げる前提）。commit・push・`/Applications` への入れ替えもしていない。

## 0. 着手前の S4a の確認の補完

S4a は指揮役がテストと clippy を流し直していなかったため、S4b の変更の前に流した（2026-12-10 0:12〜0:17、ロードアベレージ 3〜7）。失敗・警告は無く、直したものは無い。

```
cargo test -j 4
test result: ok. 6 passed; 0 failed; …    （teraclaw-cli）
test result: ok. 66 passed; 0 failed; …   （teraclaw-core）
test result: ok. 28 passed; 0 failed; …   （teraclaw-editor）
test result: ok. 20 passed; 0 failed; …   （teraclaw-files）
test result: ok. 3 passed; 0 failed; …    （teraclaw-zeroclaw、ほかの結合テスト 3・6・3・11・10・10 件もすべて ok）
cargo test -p teraclaw-app -j 4
test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.70s
cargo clippy --all-targets -j 4                 → 警告 0（Finished `dev` profile … in 7.80s）
cargo clippy -p teraclaw-app --all-targets -j 4 → 警告 0（Finished `dev` profile … in 1m 49s）
```

## 1. 作ったもの・変えたもの

| ファイル | 内容 |
|---|---|
| `crates/teraclaw-files/src/git.rs`（新規） | `git` コマンドの呼び出し（[`Git::run`]: 引数は配列、`--no-optional-locks`・`--literal-pathspecs`・`-c core.fsmonitor=false`・`GIT_TERMINAL_PROMPT=0`・`GIT_OPTIONAL_LOCKS=0`、時間の上限、出力は別スレッドでバイト列のまま読む）、リポジトリの検出（`rev-parse --show-toplevel --absolute-git-dir`）、`git status --porcelain=v2 -z --branch --untracked-files=all` の解釈（ブランチ・上流との差・変更・名前の変更・衝突・未追跡、空白と日本語のパス、UTF-8 でないパス）、HEAD の内容（`ls-tree -l -z` で大きさを見てから `cat-file blob`） |
| `crates/teraclaw-files/src/watch.rs`（新規） | 監視の範囲の計画（再帰しない場所だけ、上限 400、`target`・`node_modules` 等を除く）、出来事の分類（自分の一時ファイル・`.git` の中のロック等を捨てる）、まとめ（デバウンス）、同じリポジトリの取り直しの間隔の下限 |
| `crates/teraclaw-editor/src/hunks.rs`（新規） | 差分の塊（`similar` の Myers 法、前後 3 行、時間の上限）、塊だけを戻した内容の計算、Kit に渡す unified diff、ディスクへの塊の取り消し（S4a の安全な保存を通す）とその取り消し（⌘Z） |
| `crates/teraclaw-editor/src/history.rs` | 記録の種類に `revert_hunk` を足した |
| `crates/teraclaw-app/src/app/files.rs`・`files/git_list.rs`（新規） | F の Git タブ（ブランチ・上流との差・件数・変更の一覧・更新のボタン）、フォルダのタブごとのリポジトリの状態、監視の知らせの反映（見えている階層の木の読み直し・Git の取り直し） |
| `crates/teraclaw-app/src/app/diff_view.rs`（新規） | D の差分のタブ（Kit の `Diff`／`DiffState`）、塊ごとの「Revert Hunk」、確認の帯、⌘Z、Unified ⇄ Split、前・次の変更、Open File |
| `crates/teraclaw-app/src/app/watcher.rs`（新規） | `notify` での監視（再帰しない）、まとめて反映、窓が裏のときの間隔、監視できないときの扱い |
| `crates/teraclaw-app/src/app/editor.rs` | 差分のタブを同じタブの帯に並べる（`open_diff`）、未保存の判定（`is_dirty_path`）、監視の知らせで開いているファイルを調べる・差分を作り直す、差分のタブを選んだ時・窓が前面に戻った時の作り直し |
| `crates/teraclaw-app/src/app/{workspace,chrome,mod,settings}.rs`・`src/assets.rs` | 組み込み、G のブランチ、⌘Z の割り当て（`DiffView`）、⌘R で Git も取り直す、環境変数（§6）、Kit の既定の組に無いアイコン（`file-diff`・`git-branch`）を `icon_assets!` で 2 つだけ埋め込む |
| `Cargo.toml`（teraclaw-app・teraclaw-editor）・`Cargo.lock` | `notify`（app）・`similar`（editor）を直接の依存に。どちらも既に Cargo.lock にあった版で、パッケージは増えていない（Cargo.lock の差分は依存の行 2 行だけ） |
| `scripts/s4b_check.py`（新規） | 流れの確認（`flows`）・撮影（`shots`）・計測（`measure`） |
| `docs/steps/S4b/*.png` | 代表の画面 4 枚 |

## 2. 画面と操作（文言はすべて英語）

- **F の Git タブ**: 上の帯の「Files / Git」で切り替える。Git でもフォルダのタブを並べ、選んでいるタブのリポジトリを出す。帯の右に更新のボタン（↻）。
  - 1 行目: ブランチのアイコン・ブランチ名（切り離された HEAD は `abc1234 (detached)`、コミットが無ければ `(no commits)`）、上流があれば `↑ahead ↓behind`、右に件数（`7 changes`／`No changes`）。
  - 一覧: 区分 `Conflicts`・`Changes`・`Untracked`（見出しに件数）。行は「状態の印（文字＋色の四角）・ファイル名・薄い字のフォルダ（名前の変更は `← 元の名前`）」。印は `M`（黄）・`A`（緑）・`D`（赤、名前に取り消し線）・`R`/`C`（青）・`T`（黄）・`?`（緑）・`U`＝衝突（赤）。ステージ済みだけのものは右に `staged`。一覧は見えている行だけ描く（`uniform_list`）。2 万件を超えた分は「N more changes are not listed.」。
  - リポジトリでないフォルダは「Not a Git repository / This folder is not inside a Git repository.」（控えめな灰色）。git が無いときは「Git is not available」と理由。
  - 行のクリックで D に差分のタブを開く（開いていれば選んで作り直す）。
- **G**: 右側に、選んでいるフォルダのタブのリポジトリのブランチ（アイコン＋名前、差があれば `↑n ↓m`）。
- **D の差分のタブ**: タブの帯にエディタのタブと並ぶ（差分のアイコン付き。復元はしない）。
  - 上の帯: `パス — Changes since HEAD`、`+追加 −削除`、塊の数、前・次の変更（↑↓）、`Split`／`Unified`、`Open File`（通常のエディタのタブで開く）、直前の取り消しを戻すボタン（⌘Z と同じ。戻すものが無ければ押せない）。狭い窓ではボタンが次の行に折り返す。
  - 本体: GPUI Kit の `Diff`（行番号、構文の色分け、変わらない行の折りたたみ）。各塊の最後の行の下に「Hunk 2 of 3 · −1 +2 [Revert Hunk]」の行を置く（Kit の annotation）。
  - **Revert Hunk** を押すと、先に確認の帯（黄）を出す: 「Revert hunk 2 of 3 in “notes.txt”? Around line 31, the working file goes back to HEAD: 1 line comes back and 2 lines go away. You can undo with ⌘Z or File › Revert Last Save…」と、戻る行（`+ … comes back`）・消える行（`− … goes away`）を最大 12 行。`Revert Hunk`（赤）で書く、`Cancel` で閉じる。
  - 書いた後は帯（青）で「Reverted hunk 2 of 3 in “notes.txt”. Press ⌘Z to undo.」。失敗・取り消せない理由は赤い帯。
  - 未追跡・追加のファイルは全体を追加として出す（取り消しはできない旨を出す）。消されたファイルは全体を削除として出す（取り消しはできない）。バイナリ・UTF-8 でない・大きすぎる（片側 8 MB か 20 万行を超える）ものは内容を出さずに理由を出す。
- **キー**: 差分のタブにフォーカスがあるとき ⌘Z（Edit › Undo も同じ）で、そのタブで最後に行った塊の取り消しを戻す。⌘R（View › Refresh）で F の Git も取り直す。

## 3. 塊の取り消しの仕組み（PLAN §5: 計画 → プレビュー → 記録 → 実行 → 取り消し）

1. **計画**（裏のスレッド）: リポジトリを調べ、HEAD の内容（名前の変更は元のパス）と作業ツリーの内容（S4a の `read_disk`。基準＝大きさ・時刻・SHA-256 も取る）を読み、`teraclaw_editor::hunks::compute` で塊に分ける。行は改行の文字を含めて比べるので、末尾の改行の有無・CRLF もそのまま保つ。HEAD が LF だけで作業ツリーが CRLF だけのとき（Windows の `core.autocrlf`）は、HEAD の側を CRLF にそろえて比べる。Kit には、この塊から作った unified diff を渡す（**表示の塊と取り消しの塊が必ず一致する**）。
2. **プレビュー**: 確認の帯に、戻る行と消える行を出す。
3. **記録・実行**: `hunks::revert_hunk_on_disk` が「その塊の作業ツリーの行の範囲を、HEAD の行の範囲に置き換えた内容」を計算し、S4a の `save`（`SaveMode::CheckConflict`、記録の種類 `revert_hunk`）で書く。差分を作った後に外で書き換わっていれば**書かずに衝突**として止め、差分を作り直す。保存の前の内容は `設定フォルダ/history/` に残る。一時ファイル → fsync → rename。
4. **取り消し**: ⌘Z は `hunks::undo_revert`（その記録が今も最新で、ディスクがその保存の直後のままのときだけ、S4a の `revert_last` で書き戻す）。File › Revert Last Save…（S4a）でも同じ記録から戻せる。戻すのも記録されるので、取り消しの取り消しは Revert Last Save… でできる。
5. **止める条件**: エディタで同じファイルに保存していない変更があるとき（「Save or discard them first」）、HEAD に無いファイル（空になってしまう）・消されたファイル、差分の読み込みの前。
6. **git の状態は変えない**: 呼ぶのは `rev-parse`・`status`・`ls-tree`・`cat-file` だけ。インデックスも HEAD も触らない（ステージ・commit・checkout・reset・stash・push は無い）。

### 単体テスト（すべて一時フォルダ。試験用のリポジトリは `git init` し、user.name・user.email はその場で渡し、`GIT_CONFIG_GLOBAL=/dev/null`・`GIT_CONFIG_NOSYSTEM=1` で利用者の設定を読まない）

| 場合 | テスト |
|---|---|
| porcelain v2 の解釈（変更・追加・名前の変更（元のパス）・衝突・未追跡・削除、空白と日本語のパス、ブランチ・上流・ahead/behind、初回・切り離し、上限） | `parses_headers_and_all_kinds`、`initial_and_detached_heads`、`entry_limit_counts_the_rest` |
| 実物の git（変更・`git mv` の名前の変更・削除・未追跡の日本語と空白のパス、HEAD の内容、大きさの上限、`*` が広がらない） | `real_repository_status_and_head_blob` |
| `git status` がインデックスを書き換えない（監視の自己ループを防ぐ） | `status_does_not_write_the_index` |
| マージの衝突 | `conflicts_are_detected` |
| 時間の上限で子プロセスを止める、git が無い | `timeout_stops_the_child` |
| リポジトリでない | `not_a_repository_is_none` |
| 塊の分け方・1 つだけ戻す・続けて戻すと HEAD と同じ | `two_hunks_revert_independently`、`identical_has_no_hunks` |
| 末尾の改行・先頭と末尾への追加 | `missing_final_newline_and_insert_at_edges` |
| 日本語・CRLF・autocrlf のそろえ | `japanese_and_crlf_are_kept` |
| 未追跡・削除・バイナリ・UTF-8 でない・上限 | `untracked_deleted_binary_and_limits` |
| プレビューの行 | `hunk_lines_show_what_is_restored` |
| ディスクへの取り消し → ⌘Z で元に戻る → 同じ記録では二度戻せない → Revert Last Save で再び取り消し、一時ファイルが残らない | `revert_on_disk_then_undo_restores_the_file` |
| 差分を作った後の外の変更は衝突（書かない・記録しない） | `changed_since_the_diff_is_a_conflict` |
| 取り消しの後に外で変わったら ⌘Z は衝突 | `undo_refuses_after_a_later_save_or_change` |
| HEAD に無いファイルは取り消さない | `untracked_file_is_not_reverted` |
| 監視の範囲・上限・ルートより上の名前は見ない・差分・分類・まとめ・間隔の下限 | `plan_is_limited_and_skips_generated_dirs`、`plan_truncates_at_the_limit`、`diff_of_plans`、`classify_ignores_own_temp_files_and_git_internals`、`batcher_waits_for_quiet_and_caps_the_wait`、`rate_limit_delays_frequent_refreshes` |
| アプリ: Git の一覧の並び、Kit が空白と日本語のパスの patch を読める、文字数で切る、消えたフォルダの中の相対パス | `rows_are_grouped_and_sorted`、`kit_parses_our_patch_with_spaces_and_japanese`、`clip_counts_characters`、`rel_in_repo_follows_existing_parents` |

## 4. テスト・clippy・ビルド・確認スクリプトの結果

最後のコードの変更の後に流した（2026-12-10 2:38〜2:51、ロードアベレージ（1 分）3〜13）。

```
cargo test -j 4（02:50:56 開始、load 3.29）
test result: ok. 6 passed; 0 failed; …    （teraclaw-cli）
test result: ok. 66 passed; 0 failed; …   （teraclaw-core）
test result: ok. 38 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.76s   （teraclaw-editor。S4a の 28 → 38）
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.35s   （teraclaw-files。S4a の 20 → 34）
test result: ok. 3 / 3 / 6 / 3 / 11 / 10 / 10 passed; 0 failed（teraclaw-zeroclaw ほかの結合テスト）
cargo test -p teraclaw-app -j 4
test result: ok. 25 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.63s   （S4a の 21 → 25）
cargo clippy --all-targets -j 4                 → Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.47s（警告 0）
cargo clippy -p teraclaw-app --all-targets -j 4 → Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.84s（警告 0）
cargo build -p teraclaw-app --release -j 4      → Finished `release` profile [optimized] target(s) in 2m 33s（02:38:29〜02:41:03、load 8.61 → 13.17）
```

- `cargo fmt --check`: S4b で触ったファイルには差分が無い。`crates/teraclaw-zeroclaw/tests/transcript_recordings.rs` に差分が 1 か所あるが、HEAD（S4a）のままのファイルで S4b では触っていない（直していない）。
- 最初のリリースビルド（コンパイルエラーを直した後の 1 回目）は 13 分 28 秒（ほかのセッションのビルドと重なり、load 11〜21）。

### `python3 -I scripts/s4b_check.py flows`（02:41、load 10.55）

`"all_ok": true`、`"checks_failed": []`。試験用のリポジトリ（一時フォルダに `git init`。2 つの塊のある `notes.txt`、ステージ済みの名前の変更、削除、日本語のフォルダの `メモ.md`、未追跡の `new file.txt`・`新規.md`、展開していない深いフォルダ）で:

| 場合 | 確かめたこと | 結果 |
|---|---|---|
| A 塊の取り消しと ⌘Z | 一覧 7 件、差分 2 塊（`diff_open … hunks=2 ms=143.5`）、塊 2 だけを取り消す → ディスクは「塊 1 の変更は残り、塊 2 だけ HEAD」、記録 `revert_hunk`、取り消し後に Git を取り直す、⌘Z（`hunk_undo result=ok`）→ ディスクは取り消し前と同じ、一時ファイルが残らない、HEAD・ブランチは変わらない | 合格 |
| B 未保存の変更があるファイル | エディタで編集中（未保存）に取り消し → `hunk_revert result=dirty`、ディスクも記録も変わらない | 合格 |
| C 差分の後の外の変更 | 差分を開いた後に外で書き換え → `hunk_revert result=conflict`、外の内容のまま、記録なし | 合格 |
| D 監視 | 新しいファイル（ルートの直下）が一覧に出る: 2.15 秒、開いているファイルの外の変更でエディタが読み直す: 2.24 秒（どちらも窓が裏。裏のまとめ 2 秒による。窓が前面の扱いだった 1 つ前の版では 0.41 秒・0.37 秒）、`.git/index` の変更（外で `git add`）で取り直す、展開していない深いフォルダの変更は 4 秒たっても取り直さない（仕様。§11） | 合格 |
| E リポジトリでないフォルダ | 「Not a Git repository」 | 合格 |
| F 未追跡のファイル | 全体が追加として出る、取り消しは `blocked` で書かない | 合格 |

### `python3 -I scripts/s4a_check.py flows`（S4a の退行の確認）

- 02:46（load 6.95）: `'ok': True`、A〜M の 13 の場合すべて OK。
- その前の 2 回は、それぞれ別の場合が 1 つずつ落ちた（02:42 は F_revert、02:44 は I_nfd_name・J_readonly）。落ちた場合を個別に 4 回ずつ流し直すとすべて通り、ログでは保存・取り消しは正しく動いていて、S4a の確認スクリプトの待ち時間（保存 3 秒後・終了 4.5 秒後）の間にアプリの起動・保存が間に合わなかった（ロードアベレージ 6〜10、`editor_open read_ms=180` 等）ことが原因と判断した［推測を含む。S4b で起動時に git を呼ぶ分、起動直後の処理が少し増えている］。s4a_check.py は直していない。

### `python3 -I scripts/s4b_check.py shots <出力先>`

ライト・ダーク・Split と日本語・狭い窓（820×560）・リポジトリでないフォルダの 5 枚を撮り、自分で見た。代表の 4 枚を `docs/steps/S4b/` に置いた（§5 の下）。

## 5. 計測（リリース、窓は裏。`python3 -I scripts/s4b_check.py measure`、2026-12-10 02:49〜02:51、ロードアベレージ 7.21 → 3.84）

| 項目 | 値 | 上限 | 合否 |
|---|---|---|---|
| メモリ: S4a と同じ構成（一覧 3,000 件＋チャットのタブ 3＋フォルダ 3（試験用の大きなリポジトリ・teraclaw・zeroclaw）＋エディタのタブ 4）＋ Git の一覧（変更 400 件）＋差分のタブ | 起動 10 秒後 93.8 MB（ピーク 100.3 MB）、20 秒後 93.4 MB。比較: 監視なし（`TERACLAW_GIT_WATCH=0`）79.0 MB（ピーク 85.9 MB） | 400 MB | 合格 |
| 無操作時の CPU（監視あり、裏、10 秒） | 0.0 秒（`ps` の分解能は 0.01 秒）。監視なしも 0.0 秒、zeroclaw だけを Git の表示で開いても 0.0 秒 | 0.1 秒未満 | 合格 |
| `git status`（アプリと同じ引数）: zeroclaw（追跡 2,364 ファイル、変更 0。読むだけ） | 0.075・0.028・0.027・0.027・0.028 秒 | ― | ― |
| 同: 試験用の大きなリポジトリ（600 ファイル、変更 300＋未追跡 100） | 0.021〜0.022 秒 | ― | ― |
| 一覧の更新（アプリの `git_status`: `rev-parse`＋`status`＋解釈、裏のスレッド） | 大きなリポジトリ（400 件）122.9 ms、teraclaw（27 件）42.4 ms、zeroclaw（0 件）155.5〜157.5 ms | ― | ― |
| 監視の範囲の計画 | 3 フォルダ・21 か所 8.7 ms、zeroclaw だけ 3 か所 5.3 ms（上限 400 に対して切り詰めなし、失敗 0） | ― | ― |
| 差分のタブを開く（2 塊） | 97.9 ms（試験用のリポジトリ）、143.5 ms（flows） | ― | ― |
| バイナリの大きさ | 34.1 MB（35,744,960 バイト）。S4a は 32.8 MB（34,378,752） | 50 MB の目安 | 合格 |

- zeroclaw の一覧の更新が `git status` 単体より遅い（約 0.03 秒 → 約 0.16 秒）のは、起動直後に 3 つのフォルダのタブの取り直しが並ぶこと・`rev-parse` も呼ぶことによると考えている［推測。内訳は測っていない］。
- 前面の窓での計測・数百件の差分のタブ（1 ファイルに塊が数百）の計測はしていない。

### 置いた画像

- `docs/steps/S4b/s4b-light-git-diff-confirm.png`: ライト。F の Git の一覧（R・M・D・? の印、staged、日本語のフォルダ）、D の差分のタブ、Revert Hunk の確認の帯（戻る行・消える行）
- `docs/steps/S4b/s4b-dark-reverted.png`: ダーク。塊を取り消した後の帯「Reverted hunk 1 of 2 … Press ⌘Z to undo.」と残りの 1 塊
- `docs/steps/S4b/s4b-dark-split-japanese.png`: ダーク。Split の表示、日本語の行
- `docs/steps/S4b/s4b-narrow-820x560.png`: 狭い窓。未追跡のファイルの差分（取り消せない理由の表示）、帯のボタンの折り返し。塊の注記の「Revert Hunk」のボタンは右端で切れる（Kit の注記の行の幅による。残した作業）

## 6. 環境変数（確認用。`app/settings.rs` に一覧）

- `TERACLAW_GIT_LOG=1`: `git_status`・`watch_plan`・`watch_batch`・`diff_open`・`hunk_revert`・`hunk_undo` を `TERACLAW_STAT` で出す（本文は出さない）
- `TERACLAW_GIT_WATCH=0`: 監視をしない
- `TERACLAW_UI_DIFF_OPEN=パス`（`_ORIG=元のパス`、`_OPEN_AFTER=秒`、`_SPLIT=1`）
- `TERACLAW_UI_DIFF_ASK=N`・`_ASK_AFTER=秒`（確認の帯を出すだけ）、`TERACLAW_UI_DIFF_REVERT=N`・`_REVERT_AFTER=秒`（確認の帯の Revert Hunk を押したのと同じ）、`TERACLAW_UI_DIFF_UNDO_AFTER=秒`（⌘Z と同じ）

## 7. 流用したもの（R-041）

| 元 | 先 | 変えたところ |
|---|---|---|
| file-classifier `crates/fc-core/src/git_sync.rs` の `run_git_with_input`・`toplevel`（MIT、利用者のリポジトリ。読むだけ） | `teraclaw-files/src/git.rs` の `Git::run`・`repo_info` | 出力をバイト列で受ける、`--no-optional-locks`・`-c core.fsmonitor=false`・`-c core.quotepath=false`・`LC_ALL=C` を足す、待ち時間を 1 ms から伸ばす、環境を差し替えられる形（試験用の `Git::isolated`）、git が無いときを区別。ファイルの先頭に出自を書いた |

ほかに写したものは無い（差分の表示は GPUI Kit の部品、監視は `notify`）。

## 8. 足した依存

| 依存 | 版 | ライセンス | 増分 |
|---|---|---|---|
| `notify`（teraclaw-app） | 9.0.0（gpui-component が依存している版） | CC0-1.0（crates.io の表示） | 新しいパッケージ 0 |
| `similar`（teraclaw-editor） | 2.7.0（同上） | Apache-2.0 | 新しいパッケージ 0。GUI を含まない `cargo test` では similar 2.7.0 を単独でビルドする |
| Kit のアイコン `file-diff`・`git-branch` | gpui-kit-assets 0.13.0 の `icon_assets!` | ISC（Lucide） | SVG 2 つ |

## 9. 利用者に試してもらう項目（合成イベントを送らないため、確かめていないもの）

1. F の「Git」を押して一覧が出ること、↻ と ⌘R で取り直すこと。フォルダのタブを切り替えると一覧と G のブランチが替わること。
2. 一覧の行をクリック → D に差分のタブ。もう一度押すと同じタブが選ばれること。
3. 差分のタブの「Revert Hunk」を押す → 黄色の確認の帯 → 「Revert Hunk」（赤）で書く。**試すのは壊れても困らないリポジトリ（一時フォルダに複製したもの）で。**
4. 書いた直後に ⌘Z（差分のタブにフォーカスがあるとき）で元に戻ること。Edit › Undo でも同じこと。File › Revert Last Save… でも戻せること。
5. 同じファイルをエディタで編集中（● が付いた状態）に Revert Hunk → 断られること。
6. エージェント（または別のアプリ）がファイルを書き換えたとき、窓を前面にしたまま 1〜2 秒で一覧・開いているエディタのタブ・差分のタブに反映されること。展開していないフォルダの中の変更は、窓を前面に戻す・↻・⌘R で反映されること（§11）。
7. Split ⇄ Unified、↑↓（前・次の変更）、Open File。
8. 狭い窓で差分の帯のボタンが折り返すこと、Git の一覧の名前が切れても `staged` が見えること。

## 10. 計画書から変えた点と理由

- **監視の範囲**: 計画書は「`.git/HEAD`・`.git/index` と開いているファイルのフォルダ」、依頼は「展開している階層と開いているファイル、`.git` の必要な部分」。両方を合わせ、さらに **Git の一覧に出ている変更のあるファイルのフォルダ**も足した（エージェントが続けて書き換えるのは、たいてい既に変更のあるファイルのため）。`.git` は一番上（HEAD・index・MERGE_HEAD 等）と `refs/heads`。
- **差分の基準は HEAD だけ**（インデックスとの差は出さない）。ステージを操作しないので、エージェントの変更を「HEAD からの差」として見るのが分かりやすいと判断した。ステージ済みの印（`staged`）は一覧に出す。
- **確認はダイアログではなく帯**: OS のダイアログでは戻す行を見せにくく、窓だけの撮影にも写らないため、差分のタブの中に帯で出した（PLAN §5 のプレビュー）。
- **差分のタブは復元しない**（開くたびに作り直すもの）。
- **HEAD に無いファイル・消されたファイルの塊は取り消さない**（ファイルを空にする・作り直すのはファイル操作で、S4c の範囲）。
- Git の一覧は、フォルダのタブがリポジトリの一部のフォルダでも、**リポジトリ全体**の変更を出す。

## 11. 決めきれなかった点

- **監視の外の変更**: 展開していない・変更の無いフォルダの中のファイルが書き換わっても、監視には入らない（`s4b_check.py flows` の D (3) で確認: 4 秒たっても取り直さない）。窓を前面に戻す・↻・⌘R・ほかの出来事による取り直しで反映される。macOS の FSEvents は OS の側ではルートの配下全体を見ていて、`notify` が直下以外を捨てている（notify 9.0.0 の `fsevent.rs` で確認）ので、ルートを再帰で監視しても OS の負荷はほぼ同じはずだが［推測］、Linux の inotify ではフォルダごとに監視が要るため、依頼どおり再帰しない形にした。「エージェントが書き換えたファイルが 1〜2 秒で一覧に出る」を、まだ変更の無い深いフォルダのファイルにも求めるなら、macOS だけルートを再帰で監視する（生成物のフォルダは出来事を捨てる）案がある。
- 窓が裏のときの間隔（まとめ 2 秒・最長 6 秒、Git の取り直し 5 秒に 1 回まで）は、計測で決めた値ではない。
- 1 つのリポジトリの差分を、ファイルをまたいで 1 つのタブに並べる表示（Zed の「Uncommitted Changes」）は入れていない。

## 12. 残した作業

- 差分のタブの中での編集、行の選択による部分的な取り消し（Kit の `selected_lines` は使える）。
- 衝突の解決（Kit の `resolve_conflict`）。今は衝突のファイルも HEAD との差として出すだけ。
- Windows・Linux での確認（git の場所、`core.autocrlf`、inotify の監視の数）。
- 前面の窓での計測（今回は裏の窓だけ）。
- 狭い窓で、塊の注記の行の「Revert Hunk」のボタンが右端で切れる（確認の帯と上の帯のボタンは折り返す）。
- `scripts/s4a_check.py` の待ち時間が、負荷が高いときに足りないことがある（§4）。

## 13. 気づき（他のプロジェクトにも役立つもの）

- GPUI Kit の差分の部品に外で作った unified diff を渡すとき、表示の塊と操作の塊を同じ計算から作ると、塊の番号がずれない（`git diff` の出力と自前の計算を混ぜない）。
- `git status` は、ファイルの時刻だけが変わったときにインデックスを書き直す。監視していると自分の出来事で取り直しが止まらなくなるので、`--no-optional-locks`（`GIT_OPTIONAL_LOCKS=0`）を付ける。単体テストで「インデックスの時刻が変わらない」ことを確かめられる。
- GPUI の `use gpui_kit::*;` を `mod tests { use super::*; }` で取り込むと、gpui の `test` 属性まで入り、`#[test]` が「recursion limit reached」になる。テストのモジュールでは個別に取り込む。
- GPUI Kit の `gpui_kit::assets::Assets` は Lucide の全部ではなく既定の 106 個だけを埋め込む。ほかのアイコンは `icon_assets!(名前, [FileDiff, GitBranch])` で選んで足す（パスを書くだけでは何も描かれない）。
- `notify` 9 の `update_paths` は 1 つ失敗すると残りを適用しないので、`UpdatePathsError::remaining` で続ける。
- 試験用の git は、`-c user.name=… -c user.email=…` と `GIT_CONFIG_GLOBAL=/dev/null`・`GIT_CONFIG_NOSYSTEM=1` で、利用者の設定を読まず・変えずに動かせる（アプリが呼ぶ git にも同じ環境変数を渡せば、結果が利用者の設定に左右されない）。
