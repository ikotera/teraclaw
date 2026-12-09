# S3 の記録: 会話の画面（C チャット）

作業日: 2026-12-09。版は上げていない（v0.4.1 のまま。指揮役が上げる）。

## 1. 設計の要点

- **コア（GUI 非依存）**: `teraclaw-core/src/transcript.rs` の `Transcript` が、履歴（`HistoryItem` の列）と出来事（`BackendEvent`）から表示する項目の列（利用者の発言・応答・考え中・道具の呼び出し・承認・エラー・止めた・お知らせ）を組み立てる。
  - 道具の呼び出しは開始と結果を id で対にする（id の無い結果は名前で、直近の未完了のものに付ける）。状態は Running / Done / Failed / NotExecuted / Cancelled / NoResult。
  - 承認は Pending / Approved / AlwaysAllowed / Denied / TimedOut / Cancelled。残り時間は届いた時刻と `timeout_secs` から求める。
  - `apply` は変わった範囲（`Change`）を返し、画面はその範囲だけを測り直す。時刻は呼び出し側が渡す（単体テストで決まった値を使うため）。
  - 題名の自動付け（R-035）: `auto_title` が最初の発言の先頭 40 文字（文字単位、改行は空白）を返す。
- **ZeroClaw の履歴の分解**（`teraclaw-zeroclaw/src/wire.rs` の `history_items`）: user の本文の前置き `[CURRENT DATE & TIME: …]` を外して時刻の表示に回す。`[Memory context]…[/Memory context]` を除く。assistant の `<tool_call>{…}</tool_call>` と user の `[Tool results]` + `<tool_result name=…>` を道具の呼び出しと結果に分ける。前置きは記録と gateway のソース（`loop_.rs` の書式、`zeroclaw-memory` の定数）で形を確かめ、**形が完全に一致するときだけ**外す（一致しなければそのまま出す）。
- **接続**（`teraclaw-app/src/chat_conn.rs`）: タブごとに OS のスレッドを 1 本持ち、`ChatChannel`（WebSocket）と `Backend`（REST）はそのスレッドだけが呼ぶ。UI へは `ConnUpdate` をチャンネルで渡す。UI のスレッドでは通信しない。
  - 実行中は 200 ms ごとに接続を読む。待機中・承認待ちは指示のチャンネルで眠り、2 秒ごとにだけ接続を読む（ping・切断の処理）。繋いだ直後の 3 秒は短い間隔で読む。
  - 切れたら 1・2・5・10・30 秒の間隔で繋ぎ直し、繋ぎ直したら履歴を取り直す。gateway が「実行中」と言えば「Running in another connection…」を出し、3 秒ごとに問い合わせる。
  - 新しい会話は最初の送信で接続する（接続しただけで gateway が空の会話を作るため）。`?name=` は新しい会話では保存されないので、`session_start` の後に `PUT /api/sessions/{id}` で題名を付ける（実物で一覧に題名が出ることを確かめた）。
- **状態の優先**: このアプリが接続している会話の状態（承認待ち・エラー・完了・止めた）は、一覧の取得結果より優先する（`LiveState.attached`）。承認待ちは B の印・絞り込み・A の件数・C のタブの印に出る。
- **入力欄**: GPUI Kit の `Textarea`（`auto_grow(2, 10)`、`submit_on_enter(true)`）。`PressEnter { shift: false }` を受けたときに `is_composing()` が真なら送らない。実行中・送信中は送らない（gateway は実行中に来た文をそのターンに差し込むため。notes §6 の 8）。送信に失敗したら入力を消さない（gateway が受け取った時点で消す）。書きかけの入力はタブごとに持つ。

## 2. 画面の構成とキー割り当て

C の列: タブの帯（状態の印・題名・×、「＋」）→ 見出し（プロジェクト・エージェントの別名・接続の状態）→ 会話（見えている分だけ描く `list`）→ 「Working… 12s」等の行・失敗の知らせ → 入力欄と Send / Stop。

| 操作 | キー・マウス |
|---|---|
| 会話を開く | B の行をダブルクリック、または選んで Return（開いていればそのタブを選ぶ。承認待ちならカードへ移る） |
| 新しい会話 | ⌘N、タブの帯の「＋」、File › New Chat（プロジェクトの既定は B で選択中の会話のもの。見出しのメニューで変えられる） |
| タブを閉じる | ×、⌘W（タブが無ければ窓を閉じる。File › Close Tab） |
| 送信 / 改行 | Return / Shift+Return（⌘Return も送信） |
| 止める | Stop ボタン、⌘.（View › Stop） |
| 承認待ちへ移る | A の Approval のタイル、⌘⇧A（View › Go to Next Approval） |
| 道具の呼び出しを開く | 行をクリック（引数と結果の全文。結果は高さ 260 px のスクロール枠） |
| コードをコピー | コードブロックの右上のボタン |

- 承認のカード: 道具の名前、gateway が送る引数の要約（省略せずにそのまま）、自動で拒否されるまでの残り時間、Approve / Always Allow / Deny。まとめて承認する操作は作っていない。接続していないときはボタンを無効にする。
- 承認待ちの会話のタブを閉じる・窓を閉じる・終了するときは確認を出す（閉じると gateway が拒否するため）。実行中の依頼はタブを閉じても止めない。
- 開いているタブと選択中のタブは ui-state に保存し、次の起動で復元する（復元時は履歴だけ読み、表示したタブだけ接続する）。

## 3. 結果

### テスト・clippy・ビルド

```
cargo test -j 4
  teraclaw-cli unittests:            test result: ok. 5 passed; 0 failed
  teraclaw-core unittests:           test result: ok. 61 passed; 0 failed
  teraclaw-zeroclaw unittests:       test result: ok. 3 passed; 0 failed
  tests/fake_gateway.rs:             test result: ok. 5 passed; 0 failed
  tests/recordings_rest.rs:          test result: ok. 11 passed; 0 failed
  tests/recordings_ws.rs:            test result: ok. 10 passed; 0 failed
  tests/transcript_recordings.rs:    test result: ok. 10 passed; 0 failed
cargo test -p teraclaw-app -j 4:    test result: ok. 17 passed; 0 failed
cargo clippy --all-targets:                 警告 0
cargo clippy -p teraclaw-app --all-targets: 警告 0
cargo build -p teraclaw-app --release -j 4: Finished `release` profile [optimized] target(s) in 1m 48s
```

### 実物の gateway での確認（ZeroClaw 0.9.0、利用者が起動していたもの）

gateway は動いていたので、止めず・再起動せずに `zeroclaw gateway get-paircode --new` → `POST /pair` で自分用のトークンを得た（ファイル 0600 に置き、表示しない。終了後に削除）。アプリは一時の設定フォルダ・窓は裏で起動し、環境変数で操作した。モデルを呼ぶ依頼は 3 回。

| 確認 | 結果 |
|---|---|
| (a) 新しい会話で “teraclaw-s3-test: Reply with the single word: ok” | 応答「ok」が表示された。題名が自動で付き、一覧に出た。受け取ったフレーム: session_start → connected → chunk → done |
| (b) “teraclaw-s3-test: Run \`echo hello\` in the shell and tell me the output”（`TERACLAW_UI_AUTO_APPROVE=approve`） | 承認カード（shell、`approved: false, command: echo hello`）→ 自動の Approve → 道具の呼び出し（引数・結果「hello」）→ 応答 → 完了。承認の要求は tool_call より**先に**来た |
| (c) 長い依頼を送って 4 秒後に取り消し（`TERACLAW_UI_ABORT_AFTER=4`） | `aborted` を受け、「Stopped」と止めた印が出た。履歴には assistant の `[interrupted by user]` が残る |
| 履歴の表示（(b) の会話を開き直す） | 日時の前置きが外れ、時刻の表示（2026-12-09 00:24）になった。`<tool_call>` と `[Tool results]` が 1 つの道具の行にまとまった |

- S0 の記録に無い形: 取り消したターンの履歴（`[interrupted by user]`）。`docs/steps/S3/recordings/rest_history_s3.json` に置き（テスト用の会話で秘密は含まない）、`tests/transcript_recordings.rs` の `s3_live_history_parses_into_tool_pairs` の入力にした。WebSocket では未知のフレームは来なかった。
- 片付け: 作った会話 3 件（`98c77a9f-4c05-4edf-b1d4-debb72ae0b03`、`61e86448-125a-4581-9dcc-59e22ae0df60`、`1768cc96-7e35-4fc7-beba-a077c64aa8f0`）を `DELETE /api/sessions/{id}` で消した（3 件とも `deleted: true`）。自分の端末 `2eda5a17-…` を `DELETE /api/devices/{id}` で消した（「Device revoked and bearer token invalidated」）。消した後、devices.db の複製で他の 2 台（Safari on macOS、`c0166548-…`）が残っていること、`config.toml` の `paired_tokens` が 2 件であることを確かめた。
- **残ったもの**:
  - ZeroClaw の記憶（brain.db）に、テストの会話から自動で作られた 3 件: `8988a65f-…`（daily、echo の会話の要約）、`ac1a82c2-…`（daily、ok の会話の要約）、`fd0578d5-…`（conversation、key が `user_msg` の既存の記憶の本文が、取り消しのテストの依頼文に**書き換わった**）。消していない（利用者の判断が要る）。
  - `~/.zeroclaw` で `git status` は変化なし。中身が変わったのは git の管理外のファイルだけ（config.toml、data/devices.db、memory/brain.db-wal・-shm、sessions/sessions.db-wal・-shm、state/runtime-trace.jsonl）。スキルの変更は無い。
  - 実物の画面の画像は確認後に消した（リポジトリには置いていない）。

### 計測（リリースビルド、デモ、一覧 3,030 件。`scripts/s3_measure.py`）

計測時のロードアベレージは 5〜10（重い）。窓は特記の無い限り裏。

| 項目 | 上限 | 値 | 合否 |
|---|---|---|---|
| メモリ（Physical footprint。タブ 3 つ、うち 1 つが 500 メッセージ） | 200 MB | 起動 8 秒後 87.9〜94.9 MB、会話を 8 秒スクロールした後 99.8〜100.5 MB | 合格 |
| 流し込み中の CPU（逐次の chunk、300 字/秒、承認の後） | コア 1 つの 15% | 10.2〜11.6%（5 秒間） | 合格 |
| 無操作時の CPU（タブ 3 つ、裏） | 10 秒で 0.1 秒未満 | 0.03 秒（起動 8〜18 秒）、0.05 秒（スクロールの後）。直す前は 0.13・0.11 秒（下記） | 合格 |
| 無操作時の CPU（タブ 3 つ、前面） | 同上 | 0.23 秒／5 秒（起動 2〜7 秒。起動直後の履歴の読み込みと入力欄のカーソルの点滅を含む） | 未確定（10 秒の定常は測れていない。前面の試行は 2 回までのため） |
| 無操作時の CPU（S2 と同じ画面、前面） | 同上 | 0.04 秒／7 秒（起動 2〜9 秒）。S2 の修正前は 0.09 秒／10 秒 | 合格 |
| 実行中で出来事が無いとき（承認カードで止めた状態、裏） | 上限なし（参考） | 0.11〜0.18 秒／10 秒（経過時間・残り時間の表示を 1 秒に 1 回描き直す） | — |
| 初回描画（起動から、タブ 3 つを開く指定） | — | 218〜312 ms（6 回） | — |
| 長い会話のスクロール（裏、8 秒） | — | 平均 33.4 ms 間隔（裏の窓は OS が 30 fps に間引く）、最大 50〜53 ms。CPU 1.17〜1.21 秒／8.5 秒 | 参考 |
| 長い会話のスクロール（前面） | — | 取れなかった（自動スクロールの長さが 8 秒固定で、10 秒で終了させたため。`TERACLAW_RUN_SECS` で変えられるよう直した。再計測は未） | 未計測 |
| バイナリ | — | 26.8 MB（26,844,080 バイト） | — |

- **裏の窓で描き直し続けていた原因**: GPUI Kit の入力欄は、フォーカスがあると窓が裏でもカーソルの点滅（0.5 秒ごと）を始める（`gpui-base` の `input/base/state.rs` の `on_focus` が窓の状態を見ない）。タブを選ぶたびに入力欄へフォーカスを置いていたため、裏でも 0.5 秒ごとに窓全体を描き直していた。窓が裏のときはフォーカスを置かず、裏に回ったら外して前面に戻ったら戻すようにして、0.13 → 0.03 秒になった。
- 前面ではカーソルの点滅は残る（macOS の標準の入力欄と同じ）。点滅 1 回ごとの描き直しの重さ（500 メッセージの会話を表示中）は測れていない。

### 置いた画像（デモのデータ）

- `docs/steps/S3/s3-light-history.png`: ライト。500 メッセージの会話（表・引用・箇条書き・数式と mermaid はコードブロック）。
- `docs/steps/S3/s3-light-tools-approval.png`: 道具の呼び出しを開いた状態と、承認カード（残り時間、Approve / Always Allow / Deny）、「Waiting for approval…」と Stop。
- `docs/steps/S3/s3-dark-streaming-tabs.png`: ダーク。タブ 3 つ、流し込み中（Working… 7s）、コードの色分けとコピーのボタン、新しい会話が一覧の先頭に自動の題名で出ている。
- `docs/steps/S3/s3-narrow-820x560.png`: 820×560 の窓。

## 4. 利用者に試してもらう項目

合成のキー・マウスのイベントは送っていないので、次は未確認。デモ（`TERACLAW_DEMO=1 target/release/teraclaw`）で試せる。

1. 日本語入力: 入力欄で変換中に Return を押すと確定だけされ、送信されない。確定後の Return で送信される。⌘Return でも送信される（GPUI Kit の issue #3456 の再確認）。
2. Shift+Return で改行され、行が増えると入力欄が 10 行まで伸びる。
3. B の行のダブルクリックと、選んで Return で、その会話がタブに開く。既に開いていればそのタブが選ばれる。
4. ⌘N・「＋」で新しい会話。見出しのプロジェクト名を押すとメニューで変えられる。送ると一覧の先頭に自動の題名で出て、そのプロジェクトに割り当てられる。
5. 依頼を送ると、道具の呼び出し 2 つ → 承認カード → Approve で流し込み → 完了。Always Allow・Deny も押してみる。実行中に Stop（⌘.）で止まる。
6. 道具の行をクリックで開閉。コードブロックのコピーのボタンでクリップボードに入る。
7. 承認待ちのタブの × と ⌘W・窓を閉じる・⌘Q で確認が出る（デモでは、承認待ちの会話を開くと承認カードが出る）。
8. A の Approval のタイル・⌘⇧A で承認カードへ移る。
9. 前面の窓で、長い会話のスクロールが滑らか（60 fps）か。前面で 3 つのタブを開いたまま放置したときに CPU が増え続けないか（アクティビティモニタ）。
10. 実物の gateway（`TERACLAW_ZEROCLAW_TOKEN` を設定）で、承認の要る依頼を送って承認カードから Approve する。

起動時の状態を指定する環境変数: `TERACLAW_UI_OPEN=0,1,2`（一覧の N 行目を開く）、`TERACLAW_UI_ACTIVE_TAB`、`TERACLAW_UI_NEW_CHAT=1`、`TERACLAW_UI_NEW_PROJECT`、`TERACLAW_UI_SEND`、`TERACLAW_UI_DRAFT`、`TERACLAW_UI_AUTO_APPROVE=approve|always|deny`、`TERACLAW_UI_ABORT_AFTER=秒`、`TERACLAW_UI_EXPAND_TOOLS=1`、`TERACLAW_UI_SCROLL=top|approval`、`TERACLAW_UI_RESTORE_TABS=0`、`TERACLAW_UI_CHAT_AUTOSCROLL=秒`、`TERACLAW_LOG_FRAMES=1`（出来事の種類だけを標準エラーへ。本文は出さない）、`TERACLAW_DEMO_STREAM_CPS`、`TERACLAW_DEMO_SKIP_APPROVAL=1`（`app/settings.rs` の冒頭に一覧）。

## 5. 調べたこと

- **承認の要求の中身（重要）**: ZeroClaw は承認の要求に引数の**要約**（`arguments_summary`）だけを送る。要約は値ごとに 80 文字で切られ（`…` が付く）、秘密らしいキーの値は `[redacted]` になる（`zeroclaw-runtime/src/approval/mod.rs` の `summarize_args`）。しかも承認の要求は `tool_call` より先に来る（実物で確認）。このため、**承認の時点で実行される内容の全文を出すことは、今の gateway ではできない**。画面では要約をそのまま出し、切られた・伏せられたときは「The gateway shortened this summary…」と警告を出す。直すには、フォーク（ikotera/zeroclaw）の `approval_request` に引数の全文（秘密は伏せたまま）を足す改修が要る（PLAN §5 の「省略せずに出す」を満たすため。今回は行っていない）。
- **数式**: GPUI Kit の Markdown は、登録していない `$…$` を元の文字のまま出し、`$$…$$` はコードブロックとして扱う（`gpui-base` の `format/markdown.rs`）。今回はそのまま（読める形で出る）。案: `markdown_ext` の拡張点で数式の節点を登録し、Rust 製の TeX の組版（候補の調査は未）で SVG にして `svg()` で描く。
- **図（mermaid 等）**: コードブロックとして出る。案: コードブロックの言語が mermaid のときだけ、Rust 製の描画（候補は未調査）で SVG にする。Node の mermaid-cli は使わない（Rust だけの方針）。
- **会話ごとのモデルの変更**: WebSocket の `message` は `content` だけを読む（`zeroclaw-gateway/src/ws.rs` 2185 行付近）。会話ごとにモデルを変える API は無い。モデルはエージェントの別名の設定で決まるので、新しい会話でエージェントの別名を選べるようにした（gateway が 2 つ以上の別名を返すときだけメニューが出る）。
- **画像の添付**: WebSocket のターンは添付を運ばない（ws.rs のコメント「The gateway WebSocket turn does not transport ACP file attachments」）。本文中の `[IMAGE:…]` の印を多モーダルの前処理が扱う設定はあるが、gateway のホスト上のパスかデータが要り、claude_cli で効くかは未確認。今回は入れない。
- **通知・Dock のバッジ**: GPUI（gpui-pre 0.3.16）には通知とバッジの API が無い。macOS の `UNUserNotificationCenter`・`NSDockTile` は Objective-C の呼び出し（unsafe）が要るので入れていない。案: (1) GPUI の platform に通知・バッジの API を足して上流へ出す、(2) unsafe を依存先の中に閉じたクレート（`mac-notification-sys` など。未調査）を、OS ごとの切り替えの層の中だけで使う。窓のタイトルに承認待ちの件数を出すのは unsafe 不要なので、次の候補。
- **820×560 で「Connecting… / Loading…」のまま止まる現象**: **再現しなかった**。デモで 820×560 を 7 回（タブなし 4 回、タブ 1 つ 3 回）、実物の gateway で 2 回、いずれも一覧と会話が描かれた（`docs/steps/S3/s3-narrow-820x560.png`）。原因は特定できていない。S2.1 の時点の版・負荷・撮った時刻（初回の取得の前）によるものかもしれない［推測］。
- **取り消したターン**: gateway は利用者の依頼と assistant の `[interrupted by user]` を保存する。表示は応答としてそのまま出している。
- **同時の保存の失敗（直した）**: ui-state の保存が続けて走ると、一時ファイルの名前（プロセス ID だけ）がぶつかって「Save failed」になっていた。一時ファイルの名前に通し番号を足し（`fsutil.rs`、単体テストあり）、ui-state の保存は 300 ms まとめて 1 回にした。

## 6. 決めきれなかった点・残した作業

- 承認の要約が切られる件（上記）。gateway の改修をするか、警告のままにするか。
- 前面の窓での、タブ 3 つの無操作時の CPU（定常）と、長い会話のスクロールのフレーム（60 fps か）。前面の試行の上限で測れていない。
- 前面での入力欄のカーソルの点滅 1 回の描き直しの重さ。重ければ、点滅を止める設定か、会話の一覧の描き直しを避ける工夫（ビューのキャッシュ）を検討する。
- 承認待ちで止まっているとき、1 秒ごとに描き直す（0.11〜0.18 秒／10 秒）。残り時間を秒で出す限り必要。分単位の表示にすれば減らせる。
- 数式・図の描画、通知・Dock のバッジ、画像の添付、会話ごとのモデルの変更（上記の案）。
- `[interrupted by user]` を「Stopped」の表示に変えるか。
- 題名の無い会話のタブは ID の先頭 8 文字を出している。
- ダークのときタイトルバーだけライトのまま（S2 からの既知の問題）。

## 7. 他のプロジェクトにも役立つ気づき

- GPUI Kit の入力欄は、フォーカスがあると窓が裏でもカーソルの点滅で 0.5 秒ごとに描き直す。裏の窓では入力欄にフォーカスを置かない（裏に回ったら外し、前面で戻す）。
- 一時ファイルに書いて rename する保存は、一時ファイルの名前をプロセス ID だけにすると、同じプロセスの中で保存が重なったときに失敗する。呼び出しごとの通し番号を足す。
- WebSocket とコマンドを 1 本のスレッドで待つときは、実行中だけ短い間隔で読み、待機中はコマンドのチャンネルで眠って長い間隔で接続を読むと、待機中の CPU がほぼ 0 になる。
- 承認の UI を作る前に、gateway が承認の時点で何を送るか（全文か要約か、道具の呼び出しより先か後か）を実物で確かめる。

## S3.1 承認の要求の引数の全文（R-043）

実施日: 2026-12-09。PLAN §5「承認の画面に実行される内容を省略せずに出す」を満たすため、フォーク（ikotera/zeroclaw）の gateway を改修し（ikotera-v0.8.0、フォークの PLAN §8.10）、承認カードで全文を出すようにした。

### gateway 側（フォーク、ikotera-v0.8.0）

- WebSocket の `approval_request` に任意の項目を 2 つ足した。既存の `arguments_summary` はそのまま。
  - `arguments`: 道具の引数の全文（JSON）。値は切らない。秘密らしいキー（token・secret・password・api_key・auth 等を含む名前）の値は `[redacted]`。要約と違い、入れ子のオブジェクト・配列の中のキーも伏せる。
  - `arguments_truncated`: 全文が 64 KB（JSON の大きさ）を超えて切られたか。超えたときは長い文字列の値を切って（`…` で終わる）収める。
- 引数を持たない承認の要求（`raw_arguments` が無い経路）では、前と同じ形（新しい項目なし）。RPC・SSE・各チャンネルの承認は変えていない。
- 実物の形: `docs/steps/S3/recordings/ws_s31_approval_full.jsonl`（ikotera-v0.8.0）と `ws_s31_approval_summary_only.jsonl`（ikotera-v0.6.0、古い形）。一時の設定フォルダ（`--config-dir`）・別のポート（42699）・`<tool_call>` を返す偽のモデル（OpenAI 互換、Python）で gateway を起動し、同じ依頼を送って取った。承認は deny で答え、コマンドは実行していない。偽の値 `tok-should-not-leak` は `approval_request` では伏せられ、承認後の `tool_call` の `args` には伏せずに出る（gateway の既存の挙動。今回は変えていない）。

### teraclaw 側（コードの変更、版は上げていない）

- `teraclaw-core/src/model.rs`: `ApprovalRequest` に `arguments: Option<Value>`・`arguments_truncated: bool`（`serde(default)`）。
- `teraclaw-zeroclaw/src/wire.rs`: `approval_request` の `arguments`・`arguments_truncated` を任意で読む（無い・null なら `None`）。機能の問い合わせ（capabilities）は使わず、項目の有無で決める。
- `teraclaw-core/src/transcript.rs`: カードに出す内容 `ApprovalContent`（`Full { rows, truncated, redacted }`／`Summary { text, shortened }`）と `approval_content`・`argument_rows`・`summary_is_shortened`（画面側から移した）。全文は項目ごとに分け、`command`・`path`・`file_path`・`url` を先に並べる。真偽値の `approved`（ZeroClaw が承認の前後に入れる印で、実行される内容ではない）は出さない。文字列はそのまま（改行も残す）、それ以外は整形した JSON。
- `teraclaw-app/src/app/chat.rs`: 承認カードの引数の欄（`approval_arguments`）。全文があれば、項目名（小さく）と値（等幅、折り返し、省略なし）を並べ、欄の高さが 320 px を超えたら欄の中でスクロールする。`arguments_truncated` のときは警告「The arguments exceed the gateway's size limit, so it cut them (cut values end with “…”). What runs is longer than shown.」、伏せた値があるときは注記「Values of secret-looking keys are hidden by the gateway ([redacted]).」。全文の無い古い gateway では、今までどおり要約と「The gateway shortened this summary…」の警告。
- デモ: 承認を求める shell のコマンドを 80 字を超えるもの（150 字）にし、要約は gateway と同じく 80 字で切り、全文も送る。`TERACLAW_DEMO_SUMMARY_ONLY=1` で古い gateway の形（要約だけ）にできる（`app/settings.rs` の一覧に追加）。

### 確認

| 項目 | 結果 |
|---|---|
| `cargo test` | 112 件成功（10 個のテスト対象）、失敗 0 |
| `cargo test -p teraclaw-app` | 17 件成功、失敗 0 |
| `cargo clippy --all-targets`・`cargo clippy -p teraclaw-app --all-targets` | 警告 0 |
| `cargo build -p teraclaw-app --release -j 4` | 成功（7 分 22 秒） |
| 追加したテスト | core: `approval_content_shows_the_full_arguments_when_sent`・`_flags_truncated_and_redacted_arguments`・`_falls_back_to_the_summary_on_old_gateways`・`argument_rows_of_non_objects`。zeroclaw: `tests/approval_full_arguments.rs`（新しい形の記録で全文がカードに出る、古い形の記録で要約と警告、`arguments_truncated`・`null` の扱い）、`ws02_approve_flow` に「S0 の記録には全文が無い」。app: `approval_command_is_longer_than_the_gateway_summary` |
| 画面（デモ、`scripts/s2_screenshot.py`、`TERACLAW_UI_NEW_CHAT=1 TERACLAW_UI_SEND=… TERACLAW_UI_SCROLL=approval`） | `docs/steps/S3/s3.1-approval-full.png`。コマンドの全文（150 字）が等幅で 5 行に折り返して出て、崩れていない。`approved` は出ていない。`TERACLAW_DEMO_SUMMARY_ONLY=1` では要約（`…` で終わる）と黄色の警告が出ることも撮って確かめた（画像は置いていない） |

### 利用者が gateway を起動し直した後に確かめること

1. `zeroclaw --version` が `zeroclaw 0.9.0 (ikotera-v0.8.0)` であること。gateway を止めて `zeroclaw gateway start` で起動し直す。
2. teraclaw で「シェルで `echo` を使って 100 字を超える文を出して」のように、承認の要る長いコマンドを頼む。承認カードに `command` の全文が出て、末尾まで読めること。警告「The gateway shortened this summary…」が出ないこと。
3. 必要なら `TERACLAW_LOG_FRAMES=1` で起動し、`approval_request` が届いていることを確かめる（本文は出ない）。

### 残したこと

- 折り返しは GPUI の行の折り返しに任せており、`-`・`/` の位置で改行されることがある（空白と見分けにくい）。必要なら、等幅の欄だけ文字単位で折り返す。
- 承認後の `tool_call` の `args` は gateway が伏せずに送る（S3 から同じ）。画面の道具の呼び出しの「Arguments」にはそのまま出る。



## S3.2 資格情報の保管とペアリング（R-044）

### 設計

- `teraclaw-core` の `CredentialStore` は取得・保存・削除に `SecretString` を使う。テスト用にインメモリ実装も置いた。本体は `keyring` 3.6.3（二重ライセンス MIT または Apache-2.0）を対象 OS の機能に限定して使う。macOS はキーチェーン、Windows は Credential Manager、Linux は Secret Service。Windows・Linux は対象別設定のみで、この Mac での実行対象外。`gpui-kit` は 0.13.0 のまま。
- サービスは `com.ikotera.teraclaw`、アカウントは `zeroclaw:`＋末尾の `/` を除いた gateway URL。試験では `TERACLAW_KEYCHAIN_SERVICE` に `com.ikotera.teraclaw.test-` で始まる固有名を指定する。`TERACLAW_ZEROCLAW_TOKEN` が空でなければ、保管庫を読まずに優先し、その環境変数の値は保存しない。
- GUI はバックグラウンドで読んでから、一覧と会話に同じ認証設定を渡す。コードはマスクされた入力欄に貼る。`POST /pair` にだけコードをヘッダーで渡し、リダイレクトやプロキシへの転送はしない。失敗の文言は固定し、サーバーの本文は表示・記録しない。成功後に保存できなければ、コードを使ったことと、新しいコードが必要なことを伝える。
- CLI の `pair` は引数なしなら標準入力を1行読む。対話端末では入力をエコーしない。引数で渡すとシェルの履歴やプロセス一覧に載りうるため、通常は引数なしを使う。`logout` は保存された項目だけを消し、gateway の登録は取り消さない。

### 利用者に試してもらう項目

1. インストール後、Finder で `teraclaw.app` を開く。初回は **Token Not Set** と表示される。Terminal で `zeroclaw gateway get-paircode --new` を実行する。
2. **Pair with Gateway…** をチャット、Overview、または `teraclaw` メニューから開く。コードを貼り、内容が伏せ字のままになることを確認して **Pair** を押す。再起動せずに **Connected** に変わることを確かめる。その後 Finder から開き直し、設定し直さずにつながることを確かめる。`TERACLAW_ZEROCLAW_TOKEN` を設定している起動環境では、外してから保存したトークンを試す。
3. 失敗を試すなら、試験用 gateway で誤ったコードや停止中の接続先を使う。失敗理由が英語で表示され、入力欄が消えないことを確かめる。本番 gateway でわざと試行制限を起こさない。
4. 忘れる操作を試すなら、`teraclaw` メニュー → **Forget Gateway Token** → **Forget Token**。環境変数の上書きがなければ **Token Not Set** に戻る。gateway の登録は残るため、登録そのものを削除する操作とは別。

### macOS 署名の扱い

Apple の Technical Note TN2206 と TN3127 によると、macOS の従来型キーチェーンでは、作成したアプリのコード署名要件を使ってアクセスを追跡する。アドホック署名は同じ識別子だけでは更新後の一致を保証しない。ダイアログが必要なら、署名者と実行ファイルを確かめて許可する。

更新後にも許可を引き継ぐには、利用者がすでに持っている固定のコード署名証明書で、GUI と同梱 CLI の両方を署名する方針を推奨する。双方の署名を固定しても、別の実行ファイルには最初に個別の許可が要る可能性がある。保管庫のアクセス制御を全アプリに緩める方法や、権限 `600` の平文ファイルは採用しない。証明書を新設することも、キーチェーンの設定を変えることも行わない。

### 他のプロジェクトにも役立つ気づき

- 認証付きアプリの検証は、作成元、別プロセス、別の同梱実行ファイル、更新版で分ける。同じ資格情報のキーが使えても、OS が実行ファイルごとにアクセスを制御するため。許可待ちは別プロセスのタイムアウトで制限し、試験用項目だけを片付ける。

### 検証記録

- `Cargo.lock` の追加は全対象で 26 個、削除は 0 個。macOS の通常依存に限ると GUI は 1 個（`keyring`）、CLI は 3 個（`keyring` と、入力のエコーを消す `rpassword` 7.5.5〈Apache-2.0〉、その `rtoolbox`）。既存の `security-framework` 3.7.0 を共有する。`cargo tree` で Windows の Credential Manager と Linux の同期 Secret Service の依存選択を確認した。
- リリースビルドを閉じたローカルポート、一時設定、専用サービス名で起動し、[Token Not Set](S3/s3.2-token-not-set.png) の Overview・チャットのボタンと、[ペアリングダイアログ](S3/s3.2-pair-dialog.png) の説明・空欄・Pair / Cancel を目視した。合成入力は使っていない。
- キーチェーン実測（開発バイナリ＋一時のアドホック署名 `.app`、偽の gateway）: 同梱 CLI の `pair` → キーチェーンに存在 → 同じ署名の別 CLI プロセスで認証付き `status` → `logout` 後に不存在を確認。CLI 経由では画面出力・標準エラーに試験用の値は出なかった。
- 同梱 GUI は環境変数での対照試験では認証付きの取得に成功。CLI が作った同一項目の読み取りでは認証リクエストが発生せず、`SecurityAgent` が現れた。異なるコードディレクトリハッシュ（`CDHash`）で再署名した CLI は、利用者による許可なしでは時間内に読み取りを終えなかった。タイムアウトした試験プロセスを終了し、元の CLI から試験用項目を削除・不存在を確認した。許可して開く部分は利用者の手動確認に残す。
- 本番 gateway は指定された読み取り専用の `/health` 確認以外に触れていない。本番サービス名のキーチェーン項目を読まず、作成・変更もしていない。
- macOS の試験は `cargo test` が 117 件、`cargo test -p teraclaw-app` が 18 件、いずれも失敗 0。`cargo clippy --all-targets` は終了 0・警告 0。既存の `rest_02` と `rest_04` で拒否と成功、`rest_03` でコード生成の応答を誤って渡した場合の拒否を確認し、429 は合成した応答で待ち秒数を試験した。
- `cargo clippy -p teraclaw-app --all-targets` も終了 0・警告 0。Windows・Linux の実機／クロスコンパイルは行っていない。
- `cargo build -p teraclaw-app --release -j 4` と `scripts/bundle.sh` は成功。既存のリリース実行ファイルとの比較（署名前）は、GUI 26,863,760 → 27,052,928 バイト（+189,168）、CLI 1,660,720 → 1,758,864 バイト（+98,144）。作った `dist/teraclaw.app` は 27 MB 表示。インストールは行っていない。
- リリースの同梱 CLI から保存した項目を同じ CLI の別プロセスで読めた。同梱 GUI も同じ項目で偽 gateway に認証できた回がある。ただし、別の試験用項目でやり直すと同梱 GUI から認証リクエストが出ず、`SecurityAgent` が現れた。CLI と GUI 間で常に無操作で読めるわけではない。GUI の Mach-O を変更して同じ識別子でアドホック再署名し、変更後の `CDHash` も確認したところ、利用者の許可なしでは読み取りを完了しなかった。CLI の再署名試験でも読み取りがタイムアウトした（その比較では識別子も変わった）。許可後に読めるか・同じ利用者環境で毎回聞かれるかは未確認。
- `pgrep -fl zeroclaw` は試験前後とも `32191 zeroclaw gateway start`。指定の `/health` は前後とも終了 0、gateway の `status` は `ok`、`restart_count` は 0。試験サービスの項目はすべて削除後に不存在を確認した。
- 再署名試験後、自分で起動した実行ファイルはすべて終了したが、OS の `SecurityAgent` の窓が残った。試験サービスの許可ダイアログが出ている場合は、許可せず閉じてよい。`codesign --verify --deep --strict dist/teraclaw.app` は終了 0。
