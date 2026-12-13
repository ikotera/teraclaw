# S4e の記録（言語サーバーによる補完・診断、MATLAB の色分け）

- 日付: 2026-12-13。実装はサブエージェント（版上げ・commit・push・CI・署名・入れ替えは親が行う。版は v0.10.0 の候補）
- 計画: [S4-plan.md](S4-plan.md) §3.5、§7.4、§10 の 9（Q20: Rust・Python・TypeScript／JavaScript、同時に 2 つまで、使わなくなって 10 分で止める）
- 要望: R-028（入力補完）、R-012（Zed を開かずに済む）、R-048（設計の制約: エディタ系のコアを teraclaw の他の部分に依存させない）
- 表記: ［実測］＝この記録の作成時に試験・計測で確かめた。［未確認］＝確かめていない。［推測］＝確かめていない見込み
- AI による入力補完（R-048 の teranote の要望）と S4f（切り出し）は混ぜていない
- 追記（2026-12-13、公開前の安全確認）: **許可していないフォルダでは言語サーバーを起動しない**ようにした（§2.2）。PLAN の Q25 は利用者の指示で決定済み

## 1. 作ったもの

| 場所 | 中身 |
|---|---|
| `crates/teraclaw-lsp/`（新しいクレート。`members`・`default-members` に追加） | 言語サーバーのクライアントのコア（GUI・teraclaw 非依存）。`framing.rs`（Content-Length の枠組み、上限 64 MiB）、`text.rs`（位置の変換: サーバーの UTF-8／UTF-16／UTF-32 ⇄ エディタの「文字の桁」）、`uri.rs`（パス ⇄ `file:` の URI）、`spec.rs`（拡張子 → サーバーの種類、根のフォルダ、コマンドの探し方）、`config.rs`（`settings.json` の `lsp` の節）、`client.rs`（1 つのサーバーのプロセス・送受信・状態・時間の上限・停止）、`manager.rs`（文書の割り当て、同時に動かす数の上限、使われないときの停止） |
| `crates/teraclaw-lsp/tests/fake_server.rs`＋`tests/fixtures/fake_lsp.py` | 偽の言語サーバー（Python の標準ライブラリだけ）との本物のプロセスの往復 14 件 |
| `crates/teraclaw-lsp/tests/real_servers.rs` | 導入済みの本物のサーバーとの往復 1 件（`#[ignore]`。Actions では流さない） |
| `crates/teraclaw-lsp/tests/independence.rs` | R-048 の制約の試験（teraclaw の他のクレート・GUI・非同期の実行環境に依存しない） |
| `crates/teraclaw-app/src/app/lsp_bridge.rs` | Kit の `EditorState` との接続（補完の提供者、診断の当て方、編集の送り、知らせ、G の表記）。依存は GPUI Kit と `teraclaw-lsp` だけ（試験で検査） |
| `crates/teraclaw-app/src/app/languages.rs` | MATLAB の文法（`tree-sitter-matlab` 1.3.4）を Kit の言語の登録簿へ足す |
| `crates/teraclaw-editor/src/matlab_highlights.scm`・`language.rs` | MATLAB の色分けの規則（GUI 非依存のクレートに置く）。拡張子 `.m` を `matlab` に |
| `editor.rs`・`workspace.rs`・`chrome.rs`・`settings.rs`・`mod.rs` | 開いたタブの割り当て・閉じる・保存・読み直し・名前の変更の知らせ、G に言語サーバーの名前と状態（未導入・落ちたときは注意の色で、押すと起動し直す）、終了時に止める、`TERACLAW_LSP=0`、確認用の `TERACLAW_UI_EDITOR_COMPLETE_AFTER` |
| `Cargo.toml`・`crates/teraclaw-app/Cargo.toml`・`Cargo.lock` | 新しく増えたクレートは `tree-sitter-matlab` 1.3.4（MIT）と自分のクレートだけ。`lsp-types` 0.97.0・`tree-sitter` 0.27.2・`rustix` は既に Cargo.lock にあった |

## 2. 設計の決定（計画からの変更を含む）

- **クレートを分けた**（計画は `teraclaw-editor` の中）: 子のプロセス・スレッド・`lsp-types` を、保存・差分のコアの試験に巻き込まないため（S4-plan §10 の 11 の理由と同じ）。teraclaw の他のクレートにも GUI にも依存しない（R-048。`tests/independence.rs`）
- **スレッドで同期に読み書き**（非同期の実行環境を持ち込まない。S1 の方針）: 1 つのサーバーに制御・読み取り・書き込み・標準エラーの 4 本。UI のスレッドは送るだけで待たない。補完の返事は関数で、診断・状態はチャンネルで UI へ渡す
- **位置**: クライアントは `general.positionEncodings: ["utf-8", "utf-16"]` を申し出て、サーバーの選んだ単位に従う（仕様で UTF-16 は必須）。Kit の `Position.character` は「文字（Unicode のスカラー値）の数」なので、コアの外に出す位置はすべて文字の桁にそろえる。サーバーへ送った版の本文の写しを制御のスレッドが持って変換する
- **同期は全文**（計画どおり）。編集が 150 ms 止まったら送り、補完の要求の直前には未送信の編集を先に送る（順番は 1 本のチャンネルで保つ）。2 MB を超える文書はサーバーに渡さない
- **診断は「押し出し」と「取りに行く」の両方**（計画からの追加）: rust-analyzer は自前の診断（型の不一致 E0308 等）を LSP 3.17 の `textDocument/diagnostic` でしか返さず、押し出し（`publishDiagnostics`）は cargo check の結果だけ、と分かった［実測: 直接の通信で確認］。クライアントの能力 `textDocument.diagnostic` と `workspace.diagnostics.refreshSupport` を示し、文書を開いた・変えたとき（250 ms 後）と `workspace/diagnostic/refresh` のときに取りに行き、押し出しの分と合わせて出す。取り消し・`retriggerRequest` は 500 ms 後に取り直す
- **古い診断は当てない**: まだ送っていない編集があるときの診断と、版の付いた診断で送った版と違うものは捨てる（Kit は編集のたびに診断を消すので、次の版の診断を待つ）。vtsls は版を付けずに送ってくる［実測］ので、その場合は未送信の編集が無いときだけ当てる
- **補完**: 同じ文書の前の要求は `$/cancelRequest` で取り消す。時間の上限 5 秒。候補は 1,000 件までに切る。補完を始める文字は英数字・`_` と、サーバーが示した文字（`.`・`:` 等）。`snippetSupport` は示さない（Kit がスニペットを展開しないため）
- **起動の候補を順に試す**（計画からの追加）: 見つからない・初期化の前に終わった候補は次へ。この Mac の `~/.cargo/bin/rust-analyzer` は rustup の代理で、本体（コンポーネント）が無く、どのツールチェーンでも即座に終わる［実測］。このため既定の候補の最後に、Zed が導入済みのサーバー（`~/Library/Application Support/Zed/languages/`、rust-analyzer は日付の最も新しいもの）を置いた。teraclaw は何も導入しない（読むだけ）
- **既定のサーバー**: Rust は rust-analyzer、Python は basedpyright → pyright、TypeScript／JavaScript は vtsls。**typescript-language-server は既定に入れない**（ワークスペースの `node_modules/typescript` を優先して動かすため。使うなら設定で明示する）
- **同時に 2 つまで**: 上限に達しているときに新しいサーバーが要ると、最も長く使われていないサーバーを止め（理由 `Limit`、G は「(paused)」）、**それが止まってから**起動する（上限を超えてプロセスが並ばない）。止めたサーバーの文書は開いたままで、次の編集・補完で起動し直して全文を送り直す
- **使われないときの停止**: 変更・補完が 10 分無いサーバーを止める（G は「(idle)」）。確かめるのは 30 秒ごと、サーバーが動いている間だけ（無操作の窓を起こし続けない）
- **落ちた・起動できない・未導入**: 自動では起動し直さない（繰り返し落ちるのを防ぐ）。知らせの帯を 1 回出し、G に注意の色で出す。押すと起動し直す。エディタは使い続けられる
- **止め方**: `shutdown` の応答を 2 秒まで待ち → `exit` → 1 秒待ってから**プロセスグループごと** SIGKILL（vtsls が起こす tsserver 等を残さない。起動時に `process_group(0)`）。アプリの終了時も同じ
- **MATLAB**: `tree-sitter-matlab` 1.3.4（ABI 15。Kit の tree-sitter 0.27 で読める）。色分けの規則は文法の helix 用の規則を元に、捕まえる名前を Kit・Zed のテーマのキー（`keyword`・`function`・`string`・`comment`・`number` 等）に置き換えた（出典と著作権の表示は `matlab_highlights.scm` の先頭）。真偽値と主な組み込みの関数は名前で見分ける。MATLAB の言語サーバーは対象外（MATLAB 本体が要る見込み［推測］。Q20 で後回し）

### 2.1 安全の方針（ワークスペースのコマンドを動かさない・外へ送らない）

- コマンドは利用者の設定（設定フォルダの `settings.json`）と既定の表からだけ決め、**プロジェクトに置いた設定は読まない**。相対パスのコマンドは拒み、`PATH` の相対の項目と、プロジェクトの根の中の項目は飛ばす（`node_modules/.bin` の差し替えで任意のコマンドを動かすのを防ぐ）。根の中の絶対パスも動かさない
- Finder から開いたアプリの `PATH` には利用者の道具が無いので、`~/.cargo/bin`・`~/.local/bin`・`/opt/homebrew/bin`・`/usr/local/bin` も探し、子の `PATH` も同じ並びにする
- rust-analyzer の既定: ビルドスクリプト（`build.rs`）・手続き的マクロ・保存時の cargo check を切る（どれもワークスペースのコードをビルドして動かす）。`CARGO_NET_OFFLINE=true`（cargo が crates.io へ取りに行かない）
- vtsls の既定: ワークスペースの TypeScript を自動で使わない（`vtsls.autoUseWorkspaceTsdk: false`）、型の定義の自動取得（npm から取る）を切る（`typescript.disableAutomaticTypeAcquisition: true`）
- basedpyright の既定: 開いているファイルだけを調べる（`diagnosticMode: openFilesOnly`）、型の検査は `standard`
- サーバーからの `workspace/applyEdit` は断る（`applied: false`）。`window/showDocument` も断る。`TERACLAW_` で始まる環境変数（gateway のトークン等）は子へ空で渡す（端末と同じ）
- **上の方針だけでは防げないもの**: rust-analyzer は `cargo metadata` を動かすので、ワークスペースの `.cargo/config.toml`（`build.rustc-wrapper` 等）や `rust-toolchain.toml`（独自のツールチェーンの場所）を通じて、ワークスペースが指す実行ファイルが動きうる［推測。cargo・rustup の仕様からの見込み。攻撃の再現はしていない］。basedpyright は利用者の `python` を動かして検索パスを調べうる［推測］。このため §2.2 の「フォルダの許可」を入れた

### 2.2 フォルダの許可（公開前の安全策。Q25 の決定）

- **許可していないフォルダでは、どの言語のサーバーも起動しない**。許可の単位は「根のフォルダ」（Rust は最も上の `Cargo.toml`、Python・TypeScript／JavaScript は最も近い目印か Git の根）、根が無いファイルはそのファイルのあるフォルダ。許可したフォルダの中（下のフォルダを含む）だけが対象
- 判定はコアの `Manager` に置き、起動につながる経路すべて（開く・編集・保存・補完・起動し直し 1 つ／全部・待ちからの起動・使われずに止めた／上限で止めた後の再開・名前の変更）で起動の前に判定し、さらに**プロセスを起こす直前（`launch`）でもう一度判定する**。許可していない文書は、根を持たないサーバーが動いていても送らない。補完はすぐ「候補なし」を返す
- **境界は実体のパス**（シンボリックリンクを解いたパス）で決める。許可したフォルダの中のリンクが外を指すファイルは、リンク先のフォルダとして判定し、リンク先の根のサーバーに割り当てる（許可したフォルダのサーバーには送らない）。まだ無いファイルは、存在する最も近い祖先を解いて判定する。`..` を含むなど解けないパスはどのフォルダの中とも判定しない。サーバーに渡すパス（URI）も実体のパスにそろえ、届いた診断はエディタのパスに直して当てる
- **許可の方法**: G に「Rust language server blocked」等（注意の色）。吹き出しに対象のフォルダ（実体のパス）と危険を出し、押すと確認の窓（フォルダのフルパス、危険の説明、「Allow Until Quit」／「Cancel」）。許可は**アプリを終えるまで**で、保存しない（次の起動では再び止まる）。取り消しの操作は無い（アプリを終えれば消える）。最初に許可していないフォルダの文書を開いたとき、言語ごとに知らせの帯を 1 回出す
- 許可していなくても、編集・保存・Git・MATLAB を含む構文の色分けはそのまま使える（色分けは tree-sitter でアプリの中で行い、外のプロセスを使わない）
- 試験は製品と同じ口（`Manager::allow_folder`・`LspHub::allow_folder`）で許可する。許可を飛ばす設定・環境変数は作っていない
- **許可した後に残る危険（保証しないこと）**:
  - 許可したフォルダでは、言語サーバーとそれが動かすプログラム（cargo・rustup・python・node 等）が、利用者と同じ権限で、そのフォルダの設定に従って動く。teraclaw はこれらを隔離（サンドボックス化）していない
  - **teraclaw は言語サーバーとその子のプロセスの通信を遮断しない**。cargo のオフライン（`CARGO_NET_OFFLINE`）や型の定義の自動取得を切る設定は、各道具がそれに従う範囲でしか効かず、通信が起きないことは保証しない。通信を見張る確認もしていない
  - 道具は許可したフォルダの外の設定も読みうる（例: cargo は作業フォルダの親のフォルダの `.cargo/config.toml` も読む、tsserver は上のフォルダの `tsconfig.json` を探しうる）［推測。各道具の仕様からの見込み。試していない］。許可は「そのフォルダとその上の設定を信頼する」意味になる
  - 判定の後にフォルダの中身やリンクを差し替えられる競合（判定と起動の間の差し替え）には対処していない

## 3. 公式仕様・導入済みの道具との照合

- 仕様: [LSP 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)（2026-12-13 に取得して該当の節を読んだ）。照合した点: Base Protocol（`Content-Length` はバイト数、見出しは ASCII、`Content-Type` の既定）、`general.positionEncodings`（UTF-16 は必須の単位）、`processId`（親が終わったらサーバーは終わる）、`initialize` の応答の前は他の要求・通知を送らない（初期化の間の文書の操作は溜めておき、応答の後に送る）、`shutdown` の後は `exit` 以外を送らない、全文の変更（範囲の無い `contentChanges`）、`textDocument/diagnostic`・`workspace/diagnostic/refresh`・`DiagnosticServerCancellationData.retriggerRequest`、行の区切り（`\n`・`\r\n`・`\r`）
- 導入済みの道具（2026-12-13、この Mac。何も導入していない）: rust-analyzer 0.3.3146-standalone（2026-12-05。Zed の導入分）、basedpyright 1.40.2・vtsls 0.3.0（Zed の導入分。node 26.5.0 は Homebrew）。`~/.cargo/bin/rust-analyzer` は rustup の代理で本体なし。pyright・typescript-language-server は無い
- 交渉の結果［実測］: rust-analyzer は `utf-8` を選び、診断を取りに行く形に対応。basedpyright・vtsls は `utf-16`

## 4. 受け入れ条件との照合

完了条件は S4-plan §3.5 と今回の依頼の項目。

| 条件 | 確かめ方 | 結果 |
|---|---|---|
| Rust の診断と補完 | `real_servers`: 一時フォルダの Cargo プロジェクト。`let 名前 = "😀"; let n: i32 = "text";` の行に E0308 が文字の桁 31（UTF-8 の単位から変換）で、`s.` に `push_str`・`len` を含む 127 件 | ［実測］通過（2 回） |
| Python の診断と補完 | 同: `y = "日本😀"; z: int = "text"` に reportAssignmentType が桁 20、`os.pa` に `path` を含む 52 件 | ［実測］通過（2 回） |
| TypeScript の診断と補完 | 同: `const s = "日本😀"; const n: number = "text";` に 2322 が桁 23、`s.toU` に `toUpperCase` を含む 21 件 | ［実測］通過（2 回） |
| JavaScript の診断と補完 | 同（vtsls を共用）: `.js` の構文の誤り 1109 が桁 21、`toUpperCase` を含む 53 件 | ［実測］通過（1 回） |
| アプリの中で未許可なら起動しない（本番の経路） | フォルダの許可を入れた後のデバッグビルドを、一時の設定フォルダ・裏の窓・一時のサンプル（Rust・Python・TypeScript）で起動し、打鍵と補完の要求を再生（`TERACLAW_UI_EDITOR_TYPE`・`TERACLAW_UI_EDITOR_COMPLETE_AFTER`）。記録は 3 言語とも `lsp_attach result=Untrusted`、補完は 0 件を 0.1 ms で返し、起動中・終了後とも `pgrep` に rust-analyzer・basedpyright・vtsls・tsserver が 0 件（実行前も 0 件） | ［実測］通過 |
| アプリの中での往復（本番の経路） | デバッグビルドを一時の設定フォルダ・裏の窓・デモで起動し、一時のサンプルを開いて記録を見た（`TERACLAW_EDITOR_LOG=1`）。3 言語とも starting → ready、診断の件数、編集後の版の診断、補完の件数 | ［実測］通過（**フォルダの許可を入れる前の版での記録**。許可した後の経路は、アプリの試験と本物のサーバーの試験で確かめ、デバッグビルドのアプリでは確かめ直していない）。画面（下線・候補の窓）の見た目は未確認 |
| 同時に最大 2 つ | 偽物: コアの `at_most_two_servers_run_and_the_least_recently_used_yields`（3 つ目は待ち → 最も古い Rust が `Limit` で止まってから起動、その間ずっと動いている数は 2 以下、止めた Rust を編集すると今度は Python が譲り、Rust に文書が送り直される）。アプリの `at_most_two_servers_run_for_open_editors`（G が「fake-rust (paused)」） | ［実測］通過。本物のサーバー 3 つを同時に開く確認はしていない（メモリ 8 GB のため） |
| 使わなくなって 10 分で止める | 偽物: `an_idle_server_stops_and_comes_back_on_the_next_edit`（9 分では止めず 10 分で止める、次の編集で起動し直して今の本文の診断が届く） | ［実測］通過（試験の時刻を進めて確認。実時間の 10 分は待っていない） |
| 未導入でも編集できる | コア `missing_servers_and_other_files_leave_editing_alone`、アプリ `missing_or_crashed_servers_leave_editing_usable`（未導入 → 知らせ 1 回、G「No Python language server」、打てる、補完は出ない） | ［実測］通過 |
| UI への遅延応答 | コア `slow_responses_do_not_block_the_caller_and_time_out`（要求の呼び出しは 50 ms 未満で戻る、5 秒の上限を 300 ms にして時間切れ → `$/cancelRequest`）、`a_newer_completion_cancels_the_older_one`。アプリ `completion_opens_the_menu_without_blocking_the_ui`（補完を 1 秒遅らせるサーバーで、2 回の打鍵が 500 ms 未満で入り、遅い返事の前は候補の窓を出さず、届いたら最後の打鍵の位置の候補を出す） | ［実測］通過 |
| 文字の位置 | 単体（日本語・絵文字・サロゲートの途中・UTF-8 の途中・範囲の外）、偽物（UTF-16 と UTF-8 の両方で診断・補完の位置と置き換えの範囲）、アプリ（`😀ERR` の診断が Kit の範囲で `ERR` を指し、行頭に 1 文字足した後も `ERR` を指す）、本物のサーバー（上の 4 言語） | ［実測］通過 |
| サーバーの終了 | `shutdown_sends_shutdown_and_exit_and_ends_the_process`（順番が shutdown → exit、プロセスが無くなる）、`a_server_ignoring_shutdown_is_killed_in_time`（4 秒以内に止まる）、`a_crash_is_reported_and_later_requests_fail_fast`、`a_server_that_exits_on_its_own_is_reported`（終了コード 3 を知らせる）、本物のサーバーで止めた後にプロセスグループが空、アプリの終了後に rust-analyzer・basedpyright・vtsls（tsserver を含む）が残らない | ［実測］通過 |
| サーバーからの要求に安全に答える | `server_requests_are_answered_without_editing_files`（`workspace/configuration` は設定の木から、`applyEdit` は断る、`processId`・作業フォルダ・`PATH`・`CARGO_NET_OFFLINE`、`TERACLAW_` の変数は空） | ［実測］通過 |
| ワークスペースのコマンドを動かさない | `resolution_never_uses_the_workspace`（相対パス・`PATH` の相対の項目・根の中の項目・根の中の絶対パスを拒む）、`defaults_turn_off_workspace_code_and_network`、`defaults_never_include_typescript_language_server` | ［実測］コマンドの決め方と既定の設定は通過。cargo・rustup がワークスペースの設定を読む経路は、§2.2 の許可で「許可したフォルダだけ」に絞った（許可した後は残る） |
| 未知のフォルダで自動起動しない（全言語・全経路） | 偽物に起動の回数を数えさせる（起動したら数えるファイルに 1 行）。コア `unallowed_folders_start_no_server_by_any_path`（Rust・Python・TypeScript・JavaScript を開き、編集・保存・補完・起動し直し 1 つと全部・11 分後の確かめ・名前の変更 → **起動 0 回**、動いている数 0）。アプリ `unallowed_folders_keep_editing_and_matlab_but_start_nothing`（打鍵・補完の打鍵・G の起動し直し・31 秒の確かめ → **起動 0 回**。編集・MATLAB の編集はそのまま。G に対象のフォルダと危険） | ［実測］通過。判定を外すと起動の試験が落ちることも確かめた（一時的に書き換えて戻した） |
| 許可したフォルダだけ起動、別の根は 0 | コア `allowing_a_folder_starts_only_its_servers_and_follows_real_paths`（2 つの根 a・b、a の中のリンクが b を指す。a を許可 → Rust が a で 1 回だけ、b の Python・TypeScript は 0 回、全部の起動し直しの後も b は 0、b の本文はどのサーバーにも届かない、リンクを通したファイルは b として扱う）、`allow_folder_rejects_missing_folders_and_dot_dot_tricks`（無いフォルダは許可しない、`..` で外へ出るパスは割り当てない）。アプリ（許可した後、このフォルダの Rust が起動して診断が届き、別の根の文書は「blocked」のまま） | ［実測］通過 |
| 外へ送らない | 既定の設定（cargo のオフライン、型の定義の自動取得を切る） | ［実測］設定が渡ることだけ。**teraclaw は通信を遮断しない。通信が起きないことは保証せず、見張った確認もしていない**（§2.2） |
| MATLAB の色分け | `matlab_query_compiles_and_captures_the_main_kinds`（規則が文法で読め、注記・キーワード・関数・組み込みの関数・引数・数・文字列・真偽値・項目・演算子を捕まえる。日本語の注記を含むサンプルを誤りなく解析）、`matlab_is_registered_with_kit`、`.m` → `matlab` | ［実測］通過。**画面での色（LightMATLAB／DarkMATLAB）は未確認** |
| R-048 の制約 | `lsp_core_depends_on_no_teraclaw_crate_nor_gui`・`sources_do_not_reach_into_other_crates`・`bridge_depends_only_on_kit_and_lsp_core` | ［実測］通過 |
| 言語サーバーのメモリを §11.2 に別に記録 | 本物のサーバーのプロセスグループの phys_footprint（`footprint`） | ［実測］§5 |

## 5. 試験と計測の結果（2026-12-13、この Mac。M1・8 GB。ロードアベレージ 4〜20 の高負荷。別のセッションのリリースビルドと重なった時間あり）

手元は対象を絞った試験だけ（`cargo` のラッパーで 1 本ずつ）。全体の試験・clippy・リリースビルド・`.app` は Actions。

```text
cargo test -p teraclaw-lsp      # unit 18 / fake_server 17（許可の 3 件を含む）/ independence 2 / real_servers 1 ignored
cargo test -p teraclaw-lsp --test real_servers -- --ignored --nocapture   # 本物のサーバー。3 回通過（3 回目は許可を入れた後。一時フォルダを製品と同じ口で許可）
cargo test -p teraclaw-editor   # 59 passed（.m → matlab の確かめを既存の試験に足した）
cargo test -p teraclaw-app      # 49 passed（既存 41＋言語サーバー 6（許可の 1 件を含む）＋MATLAB 2）。lsp_bridge の 6 件は 3 回連続で通過
cargo build -p teraclaw-app     # デバッグビルド（アプリの中での往復の確認用）。警告 0
```

本物のサーバー（`real_servers`、デバッグビルドの試験、一時フォルダの小さなサンプル）:

| サーバー | 準備完了まで | 目当ての診断まで | 補完の 1 回 | phys_footprint（プロセスグループ） |
|---|---|---|---|---|
| rust-analyzer（utf-8） | 0.7〜2.0 秒 | 8.4〜19.4 秒（標準ライブラリの索引の後に取りに行く診断で届く） | 0.7〜1.7 秒（127 件） | 366〜368 MB（1 プロセス） |
| basedpyright（utf-16） | 0.7〜1.4 秒 | 2.0〜6.8 秒 | 0.97〜1.5 秒（52 件） | 282〜291 MB（1） |
| vtsls・TypeScript（utf-16） | 0.4〜0.8 秒 | 2.0〜3.6 秒 | 0.08〜0.15 秒（21 件） | 372〜373 MB（3: vtsls と tsserver 2 つ） |
| vtsls・JavaScript | 0.4 秒 | 3.5 秒 | 0.10 秒（53 件） | 421 MB（3） |

アプリの中（デバッグビルド・裏の窓・ロードアベレージ 10〜15。リポジトリの外の使い捨ての台本で、一時フォルダにサンプルと設定フォルダを作り、`TERACLAW_DEMO=1 TERACLAW_BACKGROUND=1 TERACLAW_CONFIG_DIR=… TERACLAW_UI_FILES_OPEN=… TERACLAW_UI_EDITOR_OPEN=… TERACLAW_UI_EDITOR_CURSOR=… TERACLAW_UI_EDITOR_TYPE=… TERACLAW_UI_EDITOR_COMPLETE_AFTER=15 TERACLAW_EDITOR_LOG=1 TERACLAW_QUIT_SECS=25` で起動して `TERACLAW_STAT lsp_*` の行と `pgrep` を見た）: 補完の要求から返事まで rust-analyzer 3.3 秒（123 件）、basedpyright 3.1 秒（52 件）、vtsls 0.22 秒（21 件）。起動から 15 秒後の 1 回目なので、索引の途中を含む［推測］。

- 試験の中で見つけて直したもの: (1) 偽物の上限の試験で、起動し直したサーバーの「準備完了」と文書の送り直しの記録の順番が前後し、1 回落ちた（試験の待ち方を直した。実装は変えていない）。(2) GPUI の試験の実行器は、別のスレッドからタスクを起こすと「決定的でない」として止まる。試験では出来事を取りに行く形（`poll_events`）にし、本番だけ起こされて処理する。本番の経路は上のアプリの中での往復で確かめた
- 計測していないもの: §6

## 6. 未完・未確認・未計測（区別して書く）

**未完（作っていない）**

- 定義へ移動・ホバー・コードアクション・名前の変更・書式の整え・インレイヒント（計画で「時間が残れば」。入れていない）
- 補完の候補の詳細の取り寄せ（`completionItem/resolve`）と、候補に付く自動の `import`（`additionalTextEdits`。Kit が当てない）
- 増分の同期（全文だけ。2 MB までの文書を、打鍵ごとの補完の前にも全文で送る）
- 行の区切りの `\r` 単独（エディタは LF にそろえて持つので通常は起きない）
- 許可の取り消し（アプリを終えるまで続く）、許可の保存（毎回の起動で許可し直す）、言語ごとの設定の画面（S6）
- 言語サーバーの隔離（サンドボックス）と通信の遮断（§2.2。許可したフォルダでは利用者と同じ権限で動く）
- MATLAB の言語サーバー
- 落ちたサーバーの自動の起動し直し（意図して入れていない。押して起動し直す）

**未確認（確かめていない）**

- 前面の窓での見た目と操作: 診断の下線と吹き出し、候補の窓（↑↓・Return・Esc）、G の表記と押したときの起動し直し、知らせの帯、MATLAB の色（LightMATLAB／DarkMATLAB）。いずれも試験用の窓・裏の窓での確認だけ
- Finder から開いたときにサーバーが見つかること（`PATH` の補いは試験で確かめたが、Finder 起動は未確認）
- 本物のサーバーを 3 つ同時に開いたときの上限の動き（偽物でだけ確認）
- 外へ通信しないこと（設定を渡すだけで、通信を見張っていない。teraclaw は遮断もしない）
- 許可の確認の窓・G の「blocked」の見た目と、押したときの操作（試験は許可の口を直接呼んでいる）
- Windows・Linux（プロセスグループの停止は Unix だけ。Windows はプロセスだけ止める）

**未計測**

- アプリ全体のメモリ（サーバーを除く、§11.1 の 400 MB）・無操作の CPU（サーバーが動いている間の 30 秒ごとの確かめを含む）・バイナリの増分（`tree-sitter-matlab` の C の生成コード 3.5 MB 分）。リリースビルドが要るので Actions の成果物で親が測る
- 2 MB 近い文書での打鍵ごとの全文の送り（写し・JSON の作成）の時間
- 長く使ったときのサーバーのメモリの増え方（今回の値は小さなサンプルの直後）。vtsls の tsserver は `--max-old-space-size=3072` で起動している［実測: `ps`］ので、大きなプロジェクトでは 1 つで数 GB まで増えうる［推測］

## 7. 利用者に試してもらう手順（前面の窓で）

1. Actions の成果物の v0.10.0 を入れ、F で Rust のプロジェクト（`Cargo.toml` のあるフォルダ）を開いて `.rs` を開き、G の「Rust language server blocked」を押して許可する（手順 5）。G に「rust-analyzer (starting)」→「rust-analyzer」と出ること
2. わざと型を間違えて（`let n: i32 = "x";`）少し待ち、下線が出て、下線に重ねると説明が出ること。直すと消えること
3. `String::new().` と打って候補の窓が出ること（↑↓で選んで Return）。日本語を含む行でも、候補の置き換えが正しい位置に入ること
4. `.py`・`.ts`・`.js` を開いて同じく確かめる。3 つ目の言語を開くと、最も長く使っていないサーバーの G が「(paused)」になり、そのタブで打つと戻ること
5. 許可していないフォルダ（初めて開くプロジェクト）では、G が「… language server blocked」（注意の色）で、補完・診断が出ず、編集・MATLAB の色分けはできること。G を押すと、フォルダのフルパスと危険の説明の確認が出て、「Allow Until Quit」で起動すること。アプリを終えて開き直すと、再び止まっていること
6. `settings.json` の `lsp.python.command` を存在しないパスにして再起動し、`.py` を開くと知らせの帯が 1 回出て、G が「No Python language server」（注意の色）になり、編集はできること。G を押すと起動し直すこと
7. `.m` のファイルを開き、キーワード・注記・文字列・数が LightMATLAB／DarkMATLAB の色になること
8. アプリを終了し、`pgrep -fl "rust-analyzer|basedpyright|vtsls|tsserver"` に teraclaw が起動したものが残っていないこと

## 8. 他のプロジェクトにも役立つ気づき（PLAN §12 の候補）

- rust-analyzer は自前の診断（型の不一致等）を LSP 3.17 の「取りに行く診断」（`textDocument/diagnostic`）でしか返さない。押し出し（`publishDiagnostics`）だけのクライアントでは、cargo check を切ると構文の誤りしか出ない
- rustup の `~/.cargo/bin/rust-analyzer` は代理で、コンポーネントを入れていないと即座に終わる。言語サーバーのクライアントは「見つかった」だけで成功とせず、初期化の応答まで待って、だめなら次の候補へ移す
- 言語サーバーの子のプロセス（vtsls の tsserver、cargo 等）を残さないには、起動時に自分のプロセスグループにして、止めるときはグループごと止める
- GPUI の試験の実行器は、別のスレッドからタスクを起こすと「決定的でない」として止まる。外のスレッドから結果が届く部品は、試験では取りに行く形にし、本番の起こされる経路は別に（実物で）確かめる
- ワークスペースの設定でプログラムを動かしうる道具（言語サーバー等）は、利用者が許可したフォルダでだけ起動し、判定はプロセスを起こす直前にも置く。境界はシンボリックリンクを解いた実体のパスで決め、試験は偽物に起動の回数を数えさせて「0 回」を確かめる
- 言語サーバーの補完の位置は「サーバーの単位（UTF-8／UTF-16）」「エディタの単位（GPUI Kit は文字の数）」「バイト位置」の 3 つが混ざる。サーバーへ送った版の本文の写しを持つ側で変換し、外には 1 つの単位だけを出す
