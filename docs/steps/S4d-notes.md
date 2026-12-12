# S4d の記録（E ターミナル）

- 日付: 2026-12-13。実装はサブエージェント（版上げ・commit・push・CI・署名・入れ替えは親が行う。版は v0.9.0 の候補）
- 計画: [S4-plan.md](S4-plan.md) §3.4、§7.2、§10 の 8（Q20: タブで複数、起動フォルダは F → 会話のプロジェクト）
- 要望: R-017（E ターミナル）、R-048（エディタ系を独立した crate に。今回は設計の制約として端末とエディタのコアの独立を試験で固定）
- 表記: ［実測］＝この記録の作成時に試験・計測で確かめた。［未確認］＝確かめていない。［推測］＝確かめていない見込み

## 1. 作ったもの

| 場所 | 中身 |
|---|---|
| `crates/teraclaw-terminal/`（新しいクレート。`default-members` に入れた） | GUI・teraclaw 非依存の端末のコア。`session.rs`（PTY・読み書きのスレッド・選択・前面のプロセスの判定・閉じる順番）、`snapshot.rs`（描画用の行の写し）、`keys.rs`（キー → バイト列・貼り付け・ホイール）、`palette.rs`（16 色・256 色・24 bit、Zed のテーマの `terminal.ansi.*`）、`policy.rs`（出力によるホストの操作を自動で実行しない方針）、`launch.rs`（シェル・起動フォルダ・環境変数）、`throttle.rs`（描き直しの間引き） |
| `crates/teraclaw-terminal/tests/pty_roundtrip.rs` | 本物の PTY の往復の試験 15 件＋計測 1 件（`#[ignore]`） |
| `crates/teraclaw-terminal/tests/independence.rs` | R-048 の制約の試験（端末・エディタのコアが teraclaw の他のクレートに依存しない） |
| `crates/teraclaw-app/src/app/terminal_view.rs` | 1 つの端末の画面（`canvas` で格子に描く、キー・IME・マウス・ホイール、⌘C・⌘V・⌘A・Tab の割り当て）。依存は GPUI Kit と `teraclaw-terminal` だけ（試験で検査） |
| `crates/teraclaw-app/src/app/terminal_panel.rs` | E の区画: タブの帯（C と同じ見た目）、「＋」、閉じるときの確認 |
| `workspace.rs`・`mod.rs`・`settings.rs` | E の区画の配置、⌃`（New Terminal。File メニューにも）、区画の中の ⌘T、⌘W、窓を閉じる・終了の確認に「端末で動いているプロセス」を追加、確認用の環境変数 |
| `.github/workflows/build-macos.yml` | GUI のクレートの試験と全体の clippy（`-D warnings`）を追加（全体の試験は Actions で行う方針） |
| `Cargo.lock` | 追加のみ: `alacritty_terminal` 0.26.0・`vte` 0.15.0・`rustix-openpty` 0.2.0・`signal-hook` 0.4.x・`home`・`cursor-icon`・`miow`（Windows 用）と自分のクレート。既存の版は変えていない |

依存のライセンス: `alacritty_terminal` は Apache-2.0（teraclaw の MIT OR Apache-2.0 と両立）。gpui-terminal・Zed の端末のコードは写していない（描画・入力は gpui-pre の例と S4c までの自前のコードを手本に書いた）ので、`THIRD_PARTY_NOTICES.md` は要らない。

## 2. 設計の決定（計画からの変更を含む）

- **シェル**: 利用者のログインシェル（`$SHELL`。無ければ `/bin/zsh` → `/bin/bash` → `/bin/sh`）を `-l` で直接起動する。alacritty_terminal の既定（macOS は `/usr/bin/login` を経由）は使わない。子のプロセスをシェルそのものにすると、前面のプロセスの判定が「`tcgetpgrp` ≠ シェルの番号」で済むため。Finder から開いたアプリでも、ログインシェルなので `/etc/zprofile` の `path_helper` で `PATH` が整う［推測。Finder 起動では未確認］
- **環境変数**: `TERM=xterm-256color`・`COLORTERM=truecolor`・`TERM_PROGRAM=teraclaw`。`TERACLAW_` で始まる変数は空にする（gateway のトークン `TERACLAW_ZEROCLAW_TOKEN` を端末のプログラムへ漏らさない。alacritty_terminal は変数を足すことしかできないので空文字にする）。`LANG`・`LC_ALL`・`LC_CTYPE` が無ければ `LANG=en_US.UTF-8`
- **起動フォルダ**: F で選んでいるフォルダのタブ → B で選んでいる会話のプロジェクトのフォルダ → ホーム（存在しない候補は飛ばす）。端末の区画の中の ⌘T は、選んでいる端末と同じフォルダ
- **起動時にシェルを起動しない**（使うまで子のプロセスを持たない）。開いた端末のタブは次の起動で戻さない（Terminal のような復元は入れていない）
- **タブ**: C と同じ自前の帯。閉じる（× ・⌘W）とき、シェル以外のプロセスが前面で動いていれば「Close this terminal?」で確認する。シェルが終わったタブは残し、題名に「(exited)」と下端に「[Process completed with exit code N]」を出す（macOS の Terminal と同じ）
- **閉じる順番**（試験で見つけた不具合の対処）: 最初は「読み書きのスレッドを止めてから子に SIGHUP」としていたが、終わろうとするシェルが端末の出力の吐き出しを待って止まった（`ps` の状態 `E`。8 回中 1〜2 回）。読み書きのスレッドを動かしたまま、前面のグループとシェルに SIGHUP → 3 秒で SIGKILL → さらに 2 秒で読み書きのスレッドを止める、の順に直した。閉じる処理は別のスレッドで行い、UI を止めない
- **出力によるホストの操作をしない**（`policy.rs`）: OSC 52 のクリップボードの書き換え・読み出しは、端末の中身の設定（`Osc52::Disabled`）と方針（拒否して数える）の二重で止める。題名（OSC 0/2）は制御文字を除き 80 文字で切って表示だけ。リンク（OSC 8）・作業フォルダ（OSC 7）は何もしない。ベルは区画の印（裏のタブの丸）だけで音は鳴らさない。色・大きさの問い合わせ、端末の応答（DA・DSR）は PTY へ返すだけ
- **貼り付け**: 端末のプログラムが括る貼り付け（bracketed paste）を求めていれば `ESC[200~`…`ESC[201~` で括り、貼る文字の中の ESC を取り除く（`ESC[201~` で括りを抜けてコマンドを打たせる注入を防ぐ。Alacritty と同じ）。改行は CR にそろえる
- **キーと文字の入力**: 文字のキーは `on_key_down` で処理せず、OS の文字の入力（`EntityInputHandler::replace_text_in_range`）で受ける。日本語の変換中の文字（marked text）は端末へ送らず、カーソルの位置に下線付きで重ねて描き、確定したら送る。候補の窓の位置はカーソルの桁（`bounds_for_range`）。文字にならないキー（Return・矢印・Home/End・PageUp/Down・F1〜F12・Esc）と Ctrl＋文字は `on_key_down` でバイト列にして送る。Option は既定で特殊文字の入力（Terminal の既定と同じ。メタキーにする設定は無い）
- **Tab**: GPUI Kit の Root が Tab を「フォーカスの移動」に割り当てている。割り当ては `on_key_down` より先に効くので、端末の文脈（`Terminal`）に Tab・⇧Tab を割り当てて端末へ送る（深い文脈の割り当てが優先される）
- **描画**: `canvas` の prepaint で桁・行の数を窓の大きさから決めて端末へ伝え（変わったときだけ `TIOCSWINSZ`）、写しを取る。行ごとに「同じ見た目の文字の連続」を `shape_line` し、`force_width`（1 桁の幅、全角は 2 桁）で格子に合わせる。全角と半角は別の連続にする。背景・選択・カーソル（四角・下線・縦線・中抜き）は四角で塗る。太字の 0〜7 色は明るい色で描く（Terminal の既定と同じ）
- **描き直しの間引き**: PTY のスレッドからの知らせは容量 1 のチャンネルでまとめ、前回の描画から 16 ms 未満なら待ってから描く（`Throttle`）。カーソルは点滅させない（裏の窓・フォーカスの無い区画で描き直さない）。フォーカスが無い端末のカーソルは中抜きの四角
- **マウス**: 押して動かすと文字単位、2 回で単語、3 回で行を選ぶ。端末のプログラムがマウスを求めているとき（vim・htop の `mouse`）は選ばない（Shift を押せば選べる）。ホイールはスクロールバックを動かし、全画面のプログラム（代替画面）では上下キーとして、マウスを求めるプログラムには SGR の形で送る（Shift で常にスクロールバック）。クリックの報告（ボタン・ドラッグ）は送らない
- **配色**: 起動時に読んだテーマ（LightMATLAB / DarkMATLAB）の `terminal.ansi.*`・`terminal.foreground`・`terminal.background` を使い、外観の切り替えに追従する（描画の前に明暗が変わったら配色を差し替える）。テーマが無い側は Terminal の「Basic」に近い既定の色
- **R-048（teranote）**: `teraclaw-terminal` と `teraclaw-editor` は teraclaw の他のクレート（core・files・zeroclaw・app）に依存しない。端末の画面（`terminal_view.rs`）は GPUI Kit と `teraclaw-terminal` だけを使い、キーの割り当て（`bind_keys`）も自分で持つ。どちらも試験で検査する（`tests/independence.rs`、`view_depends_only_on_kit_and_terminal_core`）。エディタ・Markdown・テーマ・Git の画面の部品を独立した crate に切り出すのは将来のステップ（PLAN §8.2 の S4f、§9.2 の Q24）

## 3. 受け入れ条件との照合

完了条件は S4-plan §3.4 と、今回の依頼で挙げられた項目。

| 条件 | 確かめ方 | 結果 |
|---|---|---|
| 本物の PTY と VT の往復 | `echo_roundtrip_in_start_dir`: `/bin/sh` に `printf 'hello %s\n' $((6*7))` を打ち、画面の写しに `hello 42` が出る | ［実測］通過 |
| 起動フォルダ | 同上の `pwd` が一時フォルダ（`/private/var/...` の実体のパスを含む）。順番（F → 会話 → ホーム、無いフォルダは飛ばす）は `start_dir_order` | ［実測］通過。窓の F・B の選択から決まることは画面では未確認 |
| 複数タブ（独立） | `two_sessions_are_independent`（2 つの端末の出力が混ざらず、子のプロセスが別） | ［実測］通過。タブの帯の見た目・クリックは画面で未確認 |
| サイズ変更 | `resize_reaches_the_program`: 80×24 → 100×30 にして `stty size` が `30 100` | ［実測］通過。窓・区画の境界のドラッグでの変更は画面で未確認（同じ `resize` を描画の前に呼ぶ） |
| 色 | `ansi_colors_reach_the_snapshot`（赤・太字の明るい緑・256 色の 196）、単体の試験（反転・24 bit・DIM・OSC の上書き・Zed のテーマのキー） | ［実測］通過。見た目（画面の色）は未確認 |
| スクロール | `scrollback_can_be_scrolled`（200 行の出力 → 100 行さかのぼると最後の行が見えない → 最下へ戻る）、ホイールの扱い `wheel_modes` | ［実測］通過。トラックパッドの実操作は未確認 |
| コピー | `selection_is_copied_as_text`（文字・単語の選択、打つと外れる）、`mouse_selection_and_copy`（試験用の窓で、マウスを押して動かして離し、⌘C でクリップボードが `COPYME`） | ［実測］通過 |
| 貼り付け | `bracketed_paste_reaches_program_without_breakout`（括る貼り付けで `cat -v` に `^[[200~ab[201~cd` と `ef^[[201~`。貼った文字の中の ESC は除かれる）、`keys_tab_and_paste_reach_the_pty`（⌘V） | ［実測］通過 |
| 日本語 | `japanese_text_roundtrip_is_wide`（`日本語テスト` が往復し、全角 6 文字 12 桁の連続）、`ime_composition_is_sent_only_when_committed`（変換中の「にほんご」は送らず、確定した「日本語」と Return で往復、候補の窓の位置が取れる） | ［実測］通過。**本物の IME（ことえり・日本語入力プログラム）での入力は未確認**（試験は `EntityInputHandler` のメソッドを直接呼ぶ） |
| キー（vim・less・htop のカーソルキー） | `app_cursor_mode_changes_arrow_bytes`（`ESC[?1h` の後の ↑ が `^[OA`）、`keys_tab_and_paste_reach_the_pty`（文字・Tab・Return が GPUI の本物のキーの経路で届く。`cat -vt` に `a^Ib`）、単体の試験（Ctrl＋文字・F キー・修飾つきの矢印） | ［実測］通過。**`vim`・`less`・`htop`・`git log`・`claude` を画面で動かす確認は未実施** |
| 終了保護 | `busy_detection_follows_foreground_process`（`sleep 30` で動作中、Ctrl+C で入力待ちへ）、`closing_a_busy_tab_asks_first_and_ends_the_process`（試験用の窓: 動作中のタブを閉じると確認が出る、Cancel で残る、Close で閉じて `sleep` とシェルが終わる、入力待ちのタブは確認なしで閉じる）、`closing_a_busy_terminal_ends_its_processes`、`closing_ends_a_shell_that_ignores_hangup`（SIGHUP を無視するシェルも 3 秒後の SIGKILL で終わる） | ［実測］通過。窓を閉じる・⌘Q の確認の連鎖（未保存 → 承認待ち → 端末）は自動の試験が無く未確認 |
| 終了の報告 | `exit_is_reported`（`exit 3` → 終了コード 3） | ［実測］通過 |
| 出力でホストの操作をしない | `output_cannot_drive_host_operations`（OSC 52 の書き換え・読み出し、OSC 0・8・7 を出しても、届くのは題名だけで、クリップボードの読み出しへの応答がシェルに打たれない）、`host_operations_are_never_auto_executed` | ［実測］通過 |
| 秘密を子へ渡さない | `env_hides_teraclaw_secrets_and_sets_term`（`TERACLAW_` の変数は空に）、`child_env_marks_the_terminal`（PTY の中で `TERM_PROGRAM=teraclaw`） | ［実測］通過 |
| 大量の出力で UI が止まらない | コア: 20 万行の `seq` を最後まで読むまで 0.74 秒（下の §4）。描き直しは 16 ms に 1 回まで（`burst_of_wakes_is_bounded`） | ［実測］コアのみ。**画面での確認は未実施** |
| 無操作時に描き直さない | 点滅しない作り。コアの無操作の CPU は 10 秒で 0.000 秒 | ［実測］コアのみ。**アプリの無操作の CPU・メモリは未計測**（リリースビルドが要る。§5） |
| R-048 の制約 | `terminal_core_depends_on_no_teraclaw_crate`・`editor_core_depends_on_no_teraclaw_crate_nor_terminal`・`view_depends_only_on_kit_and_terminal_core` | ［実測］通過 |

## 4. 試験と計測の結果（2026-12-13、この Mac。M1・8 GB。ロードアベレージ 4〜19 の高負荷）

手元は対象を絞った試験だけ（`cargo` のラッパーで 1 本ずつ）。全体の試験・リリースビルド・`.app` は Actions。

```text
cargo test -p teraclaw-terminal                       # 3 回連続で全件通過
  unit 25 passed / independence 3 passed / pty_roundtrip 15 passed, 1 ignored（計測）
cargo clippy -p teraclaw-terminal --all-targets -- -D warnings   # 警告 0
cargo test -p teraclaw-app terminal                    # 7 passed（端末の画面・区画）
cargo test -p teraclaw-app                             # 41 passed（既存 34＋端末 7）
cargo clippy -p teraclaw-app --all-targets -- -D warnings  # 警告 0（初回は未使用のメソッド 3・引数の多い関数 1 を直した）
cargo clippy --all-targets -- -D warnings              # GUI を除く既定の対象。警告 0
cargo test -p teraclaw-terminal --test pty_roundtrip -- --ignored --nocapture measure
  MEASURE idle_cpu_10s=0.000s
  MEASURE bulk_200k_lines wall=0.74s cpu=0.68s history=2000
  MEASURE snapshot 80x24 avg=1.099ms
  MEASURE snapshot 200x60 avg=8.002ms
```

- 計測はデバッグビルド（試験のビルド）。リリースビルドでは速くなる見込み［推測］。写しは描画の前に UI のスレッドで取るので、200×60 の大きな端末ではリリースで測り直す（§5）
- 「閉じる」の試験は、直す前に 6 回中 1 回・8 回中 1 回落ち（シェルが `E` の状態で残る）、直した後は 7 回連続と全体の 3 回連続で通過

## 5. 未確認・制限

- **画面での確認は未実施**: 前面の窓での描画（字の幅・全角のそろい・色・カーソル）、`vim`・`less`・`htop`・`git log`・`claude`、本物の日本語入力（変換の候補の窓の位置）、トラックパッドのスクロール、境界のドラッグでの大きさの変更、⌘Q・窓を閉じるときの確認の連鎖。利用者に試してもらう手順は §7
- **アプリの計測は未実施**: 無操作の CPU（端末を開いた状態）、メモリ（§11.1 の 400 MB の内訳）、大量の出力中の CPU、バイナリの増分。どれもリリースビルドが要るので、Actions の成果物で親が測る
- マウスのクリック・ドラッグの報告（vim の `mouse=a` でのクリック、htop のクリック）は送らない（ホイールだけ）。Shift を押さずに選べないのはそのため
- Option をメタキーにする設定、⌘K（画面の消去）、検索（⌘F）、リンクを開く、作業フォルダの追跡（OSC 7）、タブの復元・並べ替え、端末の字体・大きさの設定（Kit の等幅の字体と大きさを使う）は無い
- 前面のプロセスの判定は Unix だけ（Windows は「判定できない」＝確認を出さない）。Windows・Linux の PTY は未確認
- シェルを `/usr/bin/login` 経由にしないので、`last`・`who` の記録には出ない（Terminal とは違う）［推測。影響は小さい］
- `SHELL` が無い環境（Finder から開いたとき）でのシェルの選び方は `/bin/zsh` を既定にした。`dscl` 等で利用者の登録のシェルを調べてはいない
- 描画は毎フレーム全部の行を `shape_line` する（GPUI の行の形のキャッシュに任せる）。大きな端末・大量の色の出力での 1 フレームの時間は未計測

## 6. 手元で流していないもの

- `cargo test`（GUI を除く全体）・リリースビルド・`.app` の組み立ては、方針どおり Actions に任せた（`build-macos.yml` に GUI のクレートの試験と全体の clippy を足した。Actions での実行は親が確かめる）。端末以外のクレートのコードは変えていないが、`Cargo.lock` に依存が足され、`rustix` の機能（`termios`・`process`）が足されて統合される
- `cargo fmt --check` は全体では流していない（`cargo fmt -p teraclaw-app` は触っていない `editor.rs` まで整形するので使わず、新しいファイルと `teraclaw-terminal` だけ整形した）

## 7. 利用者に試してもらう手順（前面の窓で）

1. Actions の成果物の v0.9.0 を入れて起動し、F でプロジェクトのフォルダのタブを選んでから ⌃`（File → New Terminal）。端末が開き、`pwd` がそのフォルダであること
2. `ls --color` 等の色、`vim`（挿入・↑↓・`:q`）、`less 長いファイル`（↑↓・PageDown・`q`）、`htop`（`q`）、`git log`、`claude` の表示と操作
3. 日本語入力に切り替えて `echo にほんご` を変換・確定し、Return。変換中の文字がカーソルの位置に出て、候補の窓がカーソルの近くに出ること
4. マウスで範囲を選んで ⌘C、別の場所で ⌘V。複数行を貼ったとき、zsh が貼り付けを括ること（貼っただけでは実行されない）
5. `sleep 100` の最中にタブの × を押すと確認が出ること。⌘Q でも確認が出ること
6. ＋で 2 つ目のタブ、境界をドラッグして E の高さを変え、`stty size` が変わること
7. システム設定で外観をダークに切り替え、端末の色が DarkMATLAB の端末の色に変わること

## 8. 他のプロジェクトにも役立つ気づき（PLAN §12 の候補）

- PTY のシェルを閉じるときは、PTY の親の側を読み続けたまま SIGHUP を送る。読むのを先に止めると、終わろうとするシェルが端末の出力の吐き出しを待って止まり（macOS の `ps` で `E`）、SIGKILL でも片付かない
- GPUI の割り当てはキーの出来事の処理（`on_key_down`）より先に効く。GPUI Kit の Root は Tab をフォーカスの移動に割り当てているので、Tab を自分で使う部品は自分の文脈に Tab を割り当てる
- macOS の `cat -v` はタブを `^I` にしない（`-t` が要る）。端末の試験で「打った Tab が届いたか」を見るときは `cat -vt`
- `stty` も前面のプロセスなので、「前面が動作中になった」だけを待って文字を送ると、`stty` が端末の設定を変えるときに先に打った文字が捨てられることがある。`stty …; echo READY; cat` のように印を出して待つ
- alacritty_terminal の PTY は親の環境変数を引き継ぎ、変数を足すことしかできない。子へ渡したくない秘密の変数は空文字で上書きする
