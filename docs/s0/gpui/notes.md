# S0: GPUI＋gpui-component（GPUI Kit）の計測

- 日付: 2026-12-08
- 環境: MacBook（Apple Silicon M1、8 コア＝高性能 4＋高効率 4、メモリ 8 GB）、macOS 27.2、外部ディスプレイ 6016×3384（UI 3008×1692、60 Hz）を主の画面に使用
- 計測の対象: `crates/teraclaw-app`（版 0.1.0）のリリースビルド `target/release/teraclaw`
- 生の値: [results.json](results.json)（`scripts/s0_gpui_measure.py` の出力）

## 1. 要約

- **§11.1 の上限は、フレームの間隔を除いて満たした。** 待機中の CPU はほぼ 0（10 秒で 0.00〜0.03 秒）、メモリは 39〜100 MB、流し込み中の CPU はコア1つの 6.7%（文字を徐々に表示する効果を有効にすると 10.7%）、初回描画は 5 回の中央値で 224〜265 ms（ただし高負荷時は 1 回ごとに 0.8〜2.1 秒まで延びた）、バイナリは 23.4 MB。
- **フレームの間隔は 33 ms（30 fps）に張り付き、「60 fps」は未達。** ただし、アプリが1フレームで使う CPU の時間（render の開始から最後の paint まで）は平均 1.8〜2.7 ms、99 パーセンタイルで 4.2〜4.6 ms しかない。30 fps の原因はアプリの処理の重さではなく、表示側（窓が前面に無いこと、この Mac の高負荷）と見ている（推測。§5.3）。利用者が窓を前面にした状態での再計測が要る。
- **計測中のこの Mac は高負荷だった**（ロードアベレージ 5〜16、エディタの再計測の時は 30 前後、スワップ使用 1.8〜1.9 GB、Hermes のデスクトップ版の描画プロセスが CPU 73% 等）。`time.sleep(0.02)` が平均 65〜69 ms かかる状態で、値は空いている Mac より悪く出ている可能性が高い。
- **GPUI＋GPUI Kit の採用は「条件付きで可」と判断する材料がそろった**（§9）。残る確認は、日本語入力（利用者の実機での確認、§8）と、前面の窓でのフレームの間隔の再計測。

## 2. 使った版と入手元

| 物 | 版 | 入手元 |
|---|---|---|
| gpui-kit（GPUI Kit の入口。GPUI・gpui-base・gpui-component・アセットをまとめて再公開する） | `=0.13.0`（2026-12-07 公開） | crates.io。リポジトリは [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)（gpui-component から改名。Apache-2.0） |
| gpui-component | 0.13.0 | 同上（gpui-kit の依存） |
| gpui-base | 0.13.0 | 同上 |
| GPUI | gpui-pre 0.3.16（「zed@344bcda のスナップショット」） | crates.io の `gpui-pre`。gpui-kit が `=` で固定する。Zed の本体の GPUI を、毎週の版として crates.io に出し直した物 |
| Rust | 1.100.1 | `rust-toolchain.toml` でこのリポジトリだけ固定（§3.2） |

- 有効にした機能: `gpui-kit` の既定（`gpui-pre`・`component`・`assets`・`x11`・`web-threads`）と `tree-sitter-rust`（エディタの色分け）。
- 依存: Cargo.lock に 815 件（他の OS 向けも含む）。この Mac のリリースビルドで実際にコンパイルしたクレートは 409 件。
- `~/Github/gpui-component` は git リポジトリではなく、中の `gpui-component/gpui-component` が git の clone（origin は `longbridgeapp/gpui-component`、6 月の時点で止まっており、上流より 33 コミット遅れ、GPUI を zed の git の main から取る）。これは使わず、crates.io の gpui-kit 0.13.0 を使った。利用者のフォークを使う場合は、まず上流（gpui-kit）に追いつかせる必要がある。
- gpui-kit は毎週（月曜ごと）に MINOR が上がり、API の変更も多い（0.5.1 → 0.13.0 の 10 か月で 8 回の MINOR）。版は `=` で固定し、上げるときにまとめて追従する。

## 3. ビルドの手順とハマった点

### 3.1 手順

```bash
cargo test                                  # teraclaw-core だけ（GUI をビルドしない）
cargo clippy --all-targets
cargo build -p teraclaw-app --release       # GUI
python3 scripts/s0_gpui_measure.py          # 4 つのモードの計測（約 6 分。docs/s0/gpui/results.json に書く）
./target/release/teraclaw list              # 手で見る（モード: empty / list / stream / editor）
```

アプリの切り替えは起動引数の1つ目（または `TERACLAW_MODE`）。環境変数の一覧は `crates/teraclaw-app/src/main.rs` の先頭にある。

### 3.2 ハマった点

1. **Rust 1.96 では gpui-pre 0.3.16 がビルドできない。** `gpui-pre-macros` が、1.96 では未安定の `str::trim_prefix` を使っている（`error[E0658]: use of unstable library feature trim_prefix_suffix`）。既定のツールチェーンは変えず、`rust-toolchain.toml` で 1.100.1 に固定した（`rustup toolchain install 1.100.1` の際に rustup 自体も 1.29.0 → 1.29.3 に更新された）。ワークスペースの `rust-version` はテンプレートの 1.95 のまま（gpui-pre 側に `rust-version` の宣言が無いため、正確な最低版は未確認）。
2. **macOS 27 のリリースビルドの回避策（`CARGO_PROFILE_RELEASE_STRIP=none`・`LTO=false`）は不要だった。** テンプレートどおり `lto = "thin"`・`codegen-units = 1` で通った。
3. **リリースビルドの1回の作り直しが 1.5〜2.6 分かかる**（1行の変更でも、LTO と `codegen-units = 1` で最後のリンクが重い）。計測用の画面の調整では `cargo check`（作り直し数秒）で型を確かめてからリリースビルドする。開発の反復には別のプロファイル（例: `lto = false`・`codegen-units = 16`）を用意すると速い（推測。未計測）。
4. **API の形が file-classifier（gpui 0.2）と違う。** `use gpui_kit::*;` で GPUI を使う（`gpui` を直接依存に足さない）。`gpui_kit::open_window` は窓を非同期に開き、`Task` を返すので `detach` する。`TextViewState`（Markdown の状態）・`EditorState`（エディタの状態）を `Entity` に持ち、要素（`TextView::new`・`Editor::new`）を毎フレーム作る形。
5. **計測の環境**: Hermes から起動したアプリは前面の窓にならない（利用者の操作を奪わないよう、`focus: false` で開いた）。この状態でフレームの間隔が 30 fps に張り付く（§5.3）。
6. `/opt/homebrew/bin/sample`（Python の別物）が macOS の `/usr/bin/sample` を隠す。プロファイルは `/usr/bin/sample` と絶対パスで呼ぶ。
7. Rust の文字列リテラルの行末の `\` は、次の行の先頭の空白も消す。生成したダミーのソースの字下げが崩れた（`\x20` で直した）。

### 3.3 ビルドの時間

| 項目 | 値 | 条件 |
|---|---|---|
| クリーンなリリースビルド | 7 分 10 秒（user 19 分 24 秒） | `-j 4`（メモリが少ないため並列を絞った）。直前に `cargo check` を済ませていたが、check の成果物はリリースでは再利用されないので、ほぼクリーンと見てよい |
| クリーンな `cargo check -p teraclaw-app` | 2 分 2 秒 | `-j 4`、Rust 1.100.1 |
| アプリだけの作り直し（リリース） | 1 分 26 秒〜2 分 36 秒 | 同上。負荷により変動 |
| 中間成果物の大きさ | 約 1.3 GB（check の時点）＋リリース分 | `~/.cargo/build.noindex/<hash>` |

## 4. 計測の方法

- メモリ: `vmmap --summary <pid>` の Physical footprint（現在値とピーク）。RSS は使わない。起動から 10 秒後と、自動の操作が終わって 3 秒後。
- 待機中の CPU: `ps -o time= -p <pid>` の 10 秒間の増分。起動後 10〜20 秒と、操作の後の 10 秒。
- 操作中の CPU: 操作の開始から終了までの `ps` の time の増分 ÷ 経過時間（コア1つに対する割合）。
- 初回描画: 起動する側が起動の直前の時刻（`TERACLAW_LAUNCH_NS`）を渡し、アプリが最初のフレームを描いた直後（最初の render で登録した `on_next_frame`）に差を出す。各モード 5 回起動し、中央値と最大を取った（計測の本番の1回とは別）。
- フレームの間隔: 自動スクロール中に、render の中で `request_animation_frame` を呼び、render が呼ばれる間隔を記録した（平均・最大・99 パーセンタイル・16.7 ms と 25 ms を超えた割合）。
- フレームの CPU の仕事: render の開始から、木の最後の要素（`canvas`）の paint までの時間。GPU の時間と、表示の待ち時間は含まない。
- 自動の操作: 起動から 22 秒後に、アプリの中のタイマーで始める。キーボード・マウスの合成イベントは送っていない。
  - list・editor: 1,500 px/秒で上下に往復するスクロールを 15 秒。
  - stream: 約 2 万字（20,660 字）の Markdown を毎秒 300 字の速さで追記する（約 69 秒）。20 ms ごとに刻むつもりだったが、この Mac ではタイマーが 65〜90 ms に延びたため、刻みのたびに経過時間から決まる位置まで足す方式にした。実際の追記は 759 回（毎秒 11 回、1回約 27 字）。

## 5. 計測値

### 5.1 §11.1 の上限との比較

| 項目 | 上限 | 結果 | 合否 |
|---|---|---|---|
| 無操作時の CPU | 10 秒で 0.1 秒未満 | 0.00〜0.03 秒（全モード、操作の前後とも） | 合格 |
| メモリ（管理と会話の画面） | 200 MB 以下 | 部品ごと: 空の窓 39 MB、一覧 1,000 件 59〜74 MB、Markdown 2 万字 79〜94 MB | 部品の段階では合格。3 プロジェクト×1,000 件を1つの画面にした状態は未計測 |
| メモリ（＋エディタ） | 400 MB 以下 | 1 万行のエディタ 78〜82 MB（ピーク 86 MB） | 部品の段階では合格 |
| 流し込み中の CPU | コア1つの 15% 以下 | 6.7%（効果なし）、10.7%（文字を徐々に表示する効果あり） | 合格（毎秒 11 回の追記の条件。§5.3） |
| 初回描画 | 0.5 秒以下 | 5 回の中央値: 空 224 ms・一覧 231 ms・Markdown 265 ms・エディタ 256 ms。ただし本番の計測の1回目は空 810 ms・エディタ 2,062 ms（高負荷時）、ビルド直後の最初の起動は 2.68 秒 | 中央値では合格。高負荷時の1回ごとの値は不合格になりうる |
| 1,000 件の一覧のスクロール | 60 fps を保つ | 間隔は平均 33.4 ms（30 fps）。CPU の仕事は平均 1.8 ms・99% 4.6 ms | 未達（原因は表示側と推測。再計測が要る） |
| 1 万行の編集・スクロール | 1 フレーム 16 ms 以内 | CPU の仕事は平均 2.7 ms・99% 4.2 ms・最大 7.0 ms（16.7 ms 超えは 0%）。間隔は 33.4 ms | CPU の仕事は合格。間隔は一覧と同じく未達。編集（文字の入力）は未計測 |
| バイナリサイズ | 50 MB 以下（目安） | 23.4 MB（24,519,712 バイト、strip なし） | 合格 |

### 5.2 モードごとの値

| モード | 10 秒後の footprint（ピーク） | 待機中の CPU（10 秒） | 操作中の CPU（コア1つ比） | 操作後の footprint（ピーク） | 操作後の待機中の CPU | 初回描画 5 回（ms） |
|---|---|---|---|---|---|---|
| empty | 39.0 MB（45.7） | 0.01 秒 | ― | ― | ― | 200 / 212 / 224 / 228 / 247 |
| list（1,000 件） | 58.5 MB（65.0） | 0.02 秒 | 9.8%（スクロール 15 秒） | 74.4 MB（80.7） | 0.01 秒 | 198 / 220 / 231 / 243 / 273 |
| stream（2 万字） | 39.6 MB（46.3） | 0.00 秒 | 6.7%（69 秒） | 78.9 MB（85.2） | 0.00 秒 | 261 / 264 / 265 / 381 / 840 |
| stream＋徐々に表示 | 39.2 MB（45.8） | 0.03 秒 | 10.7%（69 秒） | 94.1 MB（100.4） | 0.01 秒 | 未計測 |
| editor（1 万行） | 78.0 MB（84.3） | 0.02 秒 | 13.0%（スクロール 15 秒） | 81.8 MB（85.8） | 0.00 秒 | 245 / 255 / 256 / 267 / 313 |

フレーム（自動スクロール 15 秒、約 450 フレーム）:

| モード | 間隔の平均 / 最大 / 99% | 16.7 ms 超 / 25 ms 超 | CPU の仕事の平均 / 最大 / 99% | 仕事が 16.7 ms 超 |
|---|---|---|---|---|
| list | 33.44 / 52.24 / 34.50 ms | 100% / 99.6% | 1.83 / 31.01 / 4.63 ms | 0.22% |
| editor | 33.37 / 45.04 / 33.62 ms | 100% / 100% | 2.69 / 7.00 / 4.24 ms | 0% |

参考（本番とは別の短い試行）: 窓を前面にしてキーの入力先にした4秒の一覧のスクロールでは、間隔の平均が 26.3 ms（約 39% のフレームが 16.7 ms、残りが 33 ms）になった。

### 5.3 値の読み方と注意

- **30 fps の張り付き**: 窓が前面に無い状態では、間隔がほぼ正確に 33.3 ms になった。GPUI の macOS の実装には、フレームの間隔を 30 fps に下げるコードは見当たらない（`gpui-pre-macos`・`gpui-pre-apple` の display link を読んだ範囲）。アプリの仕事は 2 ms 前後なので、OS か WindowServer の側で、前面に無い窓・高負荷時のフレームを間引いていると見ている（推測）。前面にすると 16.7 ms のフレームが混ざったことも、この見方に合う。60 fps を保てるかは、空いている Mac で、利用者が窓を前面にして再計測しないと決められない。
- **タイマーの遅れ**: このとき、ターミナルから動かした Python の `time.sleep(0.02)` も平均 65〜69 ms かかった。アプリだけの問題ではない。App Nap を止める（`NSProcessInfo.beginActivityWithOptions:reason:` で UserInitiated を宣言、`TERACLAW_NO_APP_NAP=1`）、刻みを OS のスレッドの sleep に替える（`TERACLAW_TICKER=thread`）のどちらでも変わらなかった。`/usr/bin/sample` で見ると、メインスレッドは 95% の時間 待機していた（処理で詰まってはいない）。
- **流し込みの CPU の条件**: 追記は毎秒 11 回だった。実際の LLM の応答は毎秒 20〜50 回の小さな塊で届くことがあり、そのときの CPU はこれより高くなりうる（推測。未計測）。Markdown の解析は gpui-base の `TextViewState` が裏のスレッドで行い、追記は差分（`push_str`）で渡せる。全文の解析し直しはしない作り。
- **エディタの最初の計測**: 生成したソースが実際には 9,604 行だった版で一度計測した（20:55）。値は footprint 72.5→91.7 MB、スクロール中の CPU 8.6%、仕事の 99% 4.6 ms・最大 51 ms、初回描画 289 / 311 / 684 / 1,273 / 1,618 ms。行数を 1 万に直して計測し直した値（21:15）を表に載せた。
- **初回描画のばらつき**: エディタの初回描画は、最初の render まで約 260 ms、その後の最初のフレームの描き終わりまでに約 120 ms（1 万行の色分けとレイアウト）。負荷が高いと 1 回ごとに 0.7〜2.1 秒まで延びた。ビルド直後の最初の起動は 2.68 秒（新しいバイナリの検査・字体の読み込み等と推測）。
- **計測の後の見た目の修正**: 一覧の行の区切り線を窓の全幅に伸ばした（`w_full`）のは計測の後。描く要素の数は変わらないので、値への影響は小さいと見ている（推測）。
- **メモリ**: 操作の後に 15〜55 MB 増える（字形のキャッシュ・テクスチャ・Markdown の解析結果）。増えた分は操作の後も戻らないが、待機中に増え続けることはなかった（10 秒の範囲）。長時間の使用での増え方は未計測。

## 6. エディタの部品（gpui-component の `Editor`・gpui-base の `EditorState`）

gpui-base 0.13.0 と gpui-component 0.13.0 のソースと、GitHub の issue で確かめた範囲。

| 項目 | できること | できないこと・注意 |
|---|---|---|
| 構文の色分け | tree-sitter（言語ごとの機能 `tree-sitter-rust` 等、約 35 言語）。syntect も選べる。1 万行の Rust を色分けして表示できた（画面で確認） | 言語の追加は機能の追加かアプリ側での登録 |
| 大きなファイル | 1 万行で表示・スクロールの CPU の仕事は 99% で 4.2 ms、メモリは空の窓より約 39〜43 MB 多い | `EditorState::new` の説明は「単純な編集・表示が目的で、完全なコードエディタではない。約 5 万行まで」。README は「20 万行で安定」と書いており食い違う。5 万行を超えるファイルは未計測 |
| 日本語入力（IME） | macOS の入力の仕組み（`EntityInputHandler`: `marked_text_range`・`replace_and_mark_text_in_range`）を実装している。変換中の文字列（marked text）を持つ | この Mac では未確認（§8 の手順で利用者に試してもらう）。過去の不具合: 変換の後の取り消しで文字とカーソルが飛ぶ（[#2761](https://github.com/longbridge/gpui-kit/issues/2761)、解決済み）、候補の窓が入力欄の原点へ飛ぶ（[#3286](https://github.com/longbridge/gpui-kit/issues/3286)、解決済み）、⌘Return が未確定の文字を送る（[#3456](https://github.com/longbridge/gpui-kit/issues/3456)、解決済み）、フォーカスの移動後に候補の窓が残る（[#3605](https://github.com/longbridge/gpui-kit/issues/3605)、解決済み）、Windows でフォーカスが外れても変換が終わらない（[#4181](https://github.com/longbridge/gpui-kit/issues/4181)、未解決） |
| 言語サーバー（LSP） | 補完・ホバー・定義へ移動・コードアクション・診断・インレイヒント・セマンティックトークン・色の「提供者」（trait）を持つ。`lsp-types` の型で受け渡す | 言語サーバーのプロセスの起動・JSON-RPC の送受信・文書の同期は持たない（入力の部品に `std::process` の使用なし）。アプリ側で LSP のクライアントを作る必要がある（S4 の作業量に含める） |
| 差分の表示 | `gpui_component::diff`: パッチ（unified diff）を解析して、仮想化した読み取り専用の差分を表示。競合の解決（`DiffConflict`）、行の飾り。エディタ側には行・範囲・余白の飾り（`LineDecoration`・`GutterDecoration` 等） | 差分の表示は読み取り専用。「エージェントの変更の一部だけを取り込む」操作は、表示と飾りを組み合わせてアプリ側で作る（推測） |
| その他 | 折りたたみ、検索・置換、字下げの線、括弧の自動の補完、行番号、読み取り専用 | 複数カーソル・分割表示は確認していない |

## 7. ターミナルの部品（調査だけ）

- gpui-component・gpui-base に端末の部品は無い（ソースに PTY・端末のエミュレーションの実装なし）。
- 候補:
  1. **alacritty_terminal を直接使って自作**（Apache-2.0、0.26.0）。端末の状態（文字の格子・エスケープシーケンスの解析・PTY の起動）は alacritty_terminal が持ち、GPUI で格子を描く。GPUI 0.2.2＋alacritty_terminal 0.26 で端末アプリを作った例がある（[Oxide Terminal のブログ](https://blog.oxideterminal.com/2026/0925)）。
  2. **gpui-terminal**（[zortax/gpui-terminal](https://github.com/zortax/gpui-terminal)、Apache-2.0、0.1.0）。alacritty_terminal 0.25＋portable-pty の部品だが、gpui 0.2.2 に依存しており、gpui-pre 0.3.16 とは混ぜられない。移植するか、手本として読むのに使う。
  3. **Zed の `terminal`・`terminal_view`**: ライセンスが GPL-3.0-or-later（[crates/terminal/Cargo.toml](https://github.com/zed-industries/zed/blob/main/crates/terminal/Cargo.toml)）。GPUI 自体は Apache-2.0。teraclaw（MIT）にそのまま取り込めない。
- 見込み（推測）: 1 か 2 の移植で、基本の端末（色・カーソル・スクロール・コピー）は S4b で作れる。IME・マウスの報告・大量の出力の性能は別に検証が要る。

## 8. 日本語入力を利用者に試してもらう手順

エディタのモードで、macOS の日本語入力（ことえり／ライブ変換）を確かめる。計測の自動の操作は入れない。

```bash
cd ~/Github/teraclaw
TERACLAW_START_SECS=99999 ./target/release/teraclaw editor
```

1. 窓をクリックして前面にし、エディタの適当な行の末尾をクリックする（カーソルを置く）。
2. 入力ソースを日本語にし、`nihongo` と打つ。変換中の文字に下線が付き、候補の窓がカーソルのすぐ下に出るか。
3. スペースで変換し、候補を選んで Return で確定する。確定の Return で改行が入らないか。
4. 変換中に Esc で取り消せるか。変換中に ⌘Z を押したとき、確定済みの文字が壊れないか。
5. 長い文（例: `きょうはいいてんきです`）をライブ変換の有効・無効の両方で打ち、文節の区切りと確定が正しいか。
6. 行の右端・窓の下端の近くで変換し、候補の窓が画面の外にはみ出さないか。
7. 結果（問題があれば、どの手順で、何が起きたか）を WISHLIST.md か PLAN の §6 に書く。

注意: チャットの入力欄（`Textarea`）の確認は、S3 の画面ができてから同じ手順で行う（⌘Return で送る操作は [#3456](https://github.com/longbridge/gpui-kit/issues/3456) の再確認を含む）。

## 9. Windows・Linux（とモバイル）の対応状況（資料で確かめた範囲。この Mac では未確認）

- GPUI Kit の README は「macOS・Windows・Linux に1つの Rust のコードで出す」と書く（[longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)）。WebAssembly（`wasm32-unknown-unknown`）にも対応。
- gpui-pre 0.3.16 は OS ごとの実装を持つ: Windows は `gpui-pre-windows`（DirectX 11 の `gpui-pre-d3d11`）、Linux は `gpui-pre-linux`（wgpu、X11・Wayland）、macOS は Metal（`gpui-pre-platform` の Cargo.toml の target ごとの依存で確認）。
- Zed（同じ GPUI）は Windows で安定版を出している（2025-10-15、DirectX 11 と DirectWrite。[Zed のブログ](https://zed.dev/blog/zed-for-windows-is-here)）。Linux は Vulkan 1.3 のドライバーと desktop portal が要る（[Zed のインストールの説明](https://zed.dev/docs/installation)）。
- 既知の差: Windows では IME の変換がフォーカスの移動で終わらない不具合が未解決（[#4181](https://github.com/longbridge/gpui-kit/issues/4181)）。
- **iOS**: gpui-pre には `gpui-pre-ios`（「GPUI のネイティブの iOS 対応。UIKit・CoreText・Metal、文字入力、セーフエリア、タッチ」）がある。gpui-kit は `Application::with_platform` でモバイルの基盤を受け取る作りで、Android で全部品を試した報告もある（[#3310](https://github.com/longbridge/gpui-kit/issues/3310)）。PLAN §1.3・§9.2 Q4 の「GPUI は iOS に対応しない」は、2026-12 の時点では古い可能性がある。実機で動くか・App Store に出せるかは未確認。

## 10. GPUI を採用してよいかの判断材料

採用を支える点:

- メモリは、空の窓 39 MB、主要な部品を1つずつ載せても 59〜100 MB（ピーク）。Hermes のデスクトップ版（約 1.2 GB）・Zed（約 1.2 GB）と比べて 1 桁小さい。§11.1 の 200 MB・400 MB に十分な余裕がある（全部を載せた画面は未計測）。
- 待機中の CPU はほぼ 0。流し込み中の CPU は 6.7〜10.7%（Hermes の画面の約 70% の 1/7〜1/10）。
- 1 フレームの CPU の仕事は 2〜3 ms 前後で、一覧・エディタとも描画が重い兆候は無い。
- Markdown（表・コードの色分け・日本語）、仮想化した一覧、tree-sitter のエディタ、読み取り専用の差分、LSP の提供者の枠が、部品として既にある。日本語の表示に問題は無い（画面の写しで確認）。
- Rust だけで完結し、Windows・Linux に加え iOS への道もある（未確認）。

リスクと対策:

- **フレームの間隔（60 fps）が未確認**。前面の窓・空いている Mac で再計測する。改善しなければ、Zed（同じ GPUI）で同じ現象が出るかを比べる。
- **日本語入力が未確認**。§8 の手順で利用者に試してもらう。過去に IME の不具合が複数あり、修正は早い（数週間で解決）が、新しい不具合も出ている。
- **API の変更が速い**（毎週の MINOR、GPUI 自体も Zed のスナップショット）。`=` で版を固定し、数週間ごとにまとめて上げる。上げるたびに §11 の計測をやり直せるよう、`scripts/s0_gpui_measure.py` を残す。
- **新しい Rust を要求する**（1.96 では不可）。`rust-toolchain.toml` で固定する。
- **LSP のクライアントと端末は自作**（部品が無い）。S4 の作業量が大きい。
- エディタの公式の位置づけは「完全なコードエディタではない」。Zed の代わりになる編集の質（複数カーソル等）は、部品の上に積み増す必要がある。
- ビルドが重い（クリーン 7 分、作り直し 1.5〜2.6 分、中間成果物 1 GB 超）。メモリ 8 GB の Mac では並列を絞る必要がある。

## 11. 計測していないこと・推測

- 計測していない: 日本語入力、エディタでの文字の入力（編集）の速さ、前面の窓・空いている Mac でのフレームの間隔、GPU の時間、3 プロジェクト×1,000 件を1つの画面に載せた状態のメモリ、長時間の使用でのメモリの増え方、5 万行を超えるファイル、毎秒 20〜50 回の追記の流し込み、Windows・Linux・iOS での動作、ストリップ後のバイナリサイズ。
- 推測: 30 fps の原因（OS・WindowServer の側）、作り直しを速くするプロファイルの効果、ターミナルの見込み、差分の部分的な取り込みの作り方。

## 12. 他のプロジェクトにも役立つ気づき

- gpui-component は「GPUI Kit」（`gpui-kit`）に改名され、`gpui-kit` 1つの依存で GPUI（crates.io の `gpui-pre`＝Zed のスナップショット）・gpui-base・gpui-component・アセットがそろう。`use gpui_kit::*;` で書く。
- gpui-pre は新しい Rust の安定版を要求することがある。既定のツールチェーンを上げずに、`rust-toolchain.toml` でリポジトリごとに固定すると、他のプロジェクトを巻き込まない。
- 描画の計測は「フレームの間隔」と「アプリの CPU の仕事（render の開始から最後の paint まで）」を分けて記録する。間隔だけを見ると、OS 側の間引き（30 fps）をアプリの遅さと取り違える。
- 負荷の高い Mac では、20 ms の sleep が 65 ms 以上に延びる。タイマーの刻みで負荷を模擬するときは、刻みの回数ではなく経過時間から量を決める（例: 毎秒 300 字）。
- Hermes 等のエージェントから起動した GUI は前面に出さない（`focus: false`）と利用者の操作を奪わないが、その状態では表示の速さが落ちることがある。フレームの計測には前面での確認を別に要る。
- 初回描画は、ビルド直後の1回目（2.7 秒）と2回目以降（0.2 秒）で大きく違う。複数回の中央値で記録する。
- `/opt/homebrew/bin/sample` が macOS の `/usr/bin/sample` を隠すことがある。プロファイルは絶対パスで呼ぶ。
- Rust の文字列リテラルの行末の `\` は、次の行の先頭の空白も消す。字下げを保つには `\x20` 等で始める。
- Zed の `terminal`・`editor` は GPL-3.0、GPUI は Apache-2.0。MIT のアプリに Zed の部品を取り込むときはライセンスを先に確かめる。
