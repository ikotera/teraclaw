# S1（コア・ZeroClaw のアダプター・CLI）の設計メモ

- 作成日: 2026-12-08。対象: v0.2.0 からの S1 の実装（版はまだ上げていない）
- 関係する要望: R-003、R-015（R-020〜R-022、R-032〜R-037 の土台）。根拠の記録は [docs/s0/zeroclaw/notes.md](../s0/zeroclaw/notes.md)
- 表記: ［記録］＝S0 の実物の記録で確かめた。［ソース］＝gateway のソース（`~/Github/zeroclaw`）を読んで作った（実物は未記録）。［推測］は文字どおり

## 1. 構成と依存の向き

| クレート | 役割 | 依存 |
|---|---|---|
| `crates/teraclaw-core` | データモデル、共通の窓口（trait）、機能の問い合わせ、状態機械、一覧の集計、プロジェクトの対応の保存 | `serde`・`serde_json`・`thiserror` だけ（ネットワーク・非同期ランタイムなし） |
| `crates/teraclaw-zeroclaw` | ZeroClaw gateway の REST・WebSocket の型と変換、接続 | core、`ureq`（HTTP）、`tungstenite`（WebSocket） |
| `crates/teraclaw-cli` | バイナリ `teraclaw-cli` | core、zeroclaw |

`default-members` は core・zeroclaw・cli（GUI の `teraclaw-app` は含めず、今回は触っていない）。

## 2. 設計の要点

### 2.1 窓口は同期の trait（非同期ランタイムに依存しない）

- `Backend`（REST に当たる問い合わせ）と `ChatChannel`（1つの会話の接続）を同期の関数で定義した。tokio などをコアに持ち込まず、GUI は自分のバックグラウンドのスレッドから呼ぶ（UI のスレッドから呼ばない）。
- 会話の出来事は `ChatChannel::next_event(timeout)` で待ち時間を決めて1件ずつ受け取る（来なければ `Ok(None)`、閉じたら `BackendError::Closed`）。
- 自分の送信（依頼・承認への応答）も出来事（`RequestSent`・`ApprovalAnswered`）として返し、状態機械に同じ列で流し込む。
- 対応しない機能の関数は既定の実装が `BackendError::Unsupported(Feature)` を返す。アダプターは持っている機能を `capabilities()` で返し、載っていない機能は「未対応」とみなす。

### 2.2 機能の問い合わせ（ZeroClaw の判定）

`Feature` は 18 項目。ZeroClaw は notes §5 の対応表のとおり、枠の残量・トークン・全文検索・プロジェクト・逐次の流し込み・会話の作業フォルダ・承認待ちの問い合わせ・サブエージェントの進み具合を「未対応」、履歴・道具の呼び出し・承認を「一部」（注記つき）にした（`teraclaw-zeroclaw/src/caps.rs`）。

### 2.3 状態機械（`teraclaw-core/src/state.rs`）

`LiveState::apply(self, &BackendEvent) -> LiveState`（純粋な関数）で出来事を1つずつ畳み込む。

| 出来事 | 次の状態 | 備考 |
|---|---|---|
| `RequestSent` | 動作中 | 承認待ち・開いている道具・最後のエラーを消す |
| `Chunk`・`Thinking` | 動作中 | 承認待ちを消す |
| `ToolCallStarted` | 動作中 | 承認待ちを消す（ZeroClaw は承認の要求が `tool_call` より先に来る。自動拒否のときも `tool_call` が来る［記録 ws_01］） |
| `ToolCallFinished` | 動作中 | `call_id` で開いている呼び出しを閉じる |
| `ApprovalRequested` | 承認待ち | 未回答の要求を到着順に持つ |
| `ApprovalAnswered` | 動作中（未回答が残れば承認待ちのまま） | |
| `Completed` | 完了 | 完了したターンの数を足す |
| `Aborted` | 止めた | |
| `Error` | エラー | 最後のエラー（`code`・文言）を持つ。次の依頼で動作中へ |
| `SessionStarted`・`Connected`・`Notice`・`Unknown` | 変えない | |

一覧に出す状態は `effective_state(live, remote_running)`: 接続中の状態を優先し、それが終わっている（完了など）のに gateway が動作中と言うなら動作中にする。接続が無く gateway が動作中と言えば動作中、それ以外は「待機」。

記録の再現（単体テスト）: ws_01 は 待機→動作中→完了→動作中→承認待ち→動作中（120 秒で自動拒否）→完了、ws_02 は 承認待ち→承認→完了、ws_03 は 承認待ち→止めた、ws_05 の存在しない cwd は エラー（`INVALID_CWD`）。

### 2.4 一覧の集計（`teraclaw-core/src/aggregate.rs`）

- `collect_rows(backend, store, live)` で 会話の一覧＋動作中の一覧 → 行（会話・プロジェクト・状態）。動作中を問い合わせられない gateway では使わない。
- 絞り込み `RowFilter`（プロジェクト／未分類、状態、空の会話を出すか、文字）、並べ替え `SortOrder::{Updated, Project}`（プロジェクト順は未分類を最後、同じプロジェクトの中は新しい順）、件数 `summarize`（全体とプロジェクトごと、除いた空の会話の数）。
- 空の会話（発言 0 件で、動いてもいない）は既定で除く（`--all` で出す）。接続しただけで会話が作られる gateway の挙動への対処［記録 rest_50］。

### 2.5 プロジェクトの対応（`teraclaw-core/src/project.rs`）

- 保存先: `$TERACLAW_CONFIG_DIR/projects.json`（無ければ `~/.config/teraclaw/projects.json`）。形式は JSON、`version: 1`。
- 中身: `projects`（名前＋絶対パスのフォルダ）と `assignments`（`backend`＋`session_id` → プロジェクト名）。gateway が違えば同じ ID でも別の会話として扱う。
- 保存は同じフォルダの一時ファイルに書き、`sync_all` してから `rename`。
- 壊れたファイル（JSON でない、`version` が無い、型違い、UTF-8 でない）は `StoreError::Corrupt` を返し、上書きしない。新しい形式の版は `UnsupportedVersion`。CLI は書き込みのコマンドではエラーで止め、読み取り（`sessions`・`status`）では警告を出して全部を未分類として表示する。
- 存在しないプロジェクトへの対応は未分類として扱う。`project_for_folder` でフォルダ（の中）から一番深く一致するプロジェクトを引ける（GUI で会話を開くときの自動の割り当て用。CLI ではまだ使っていない）。

### 2.6 秘密の扱い

- トークンは保存しない。環境変数 `TERACLAW_ZEROCLAW_TOKEN` から読み、`SecretString`（Debug・Display は「<伏せた>」、Serialize なし）に入れる。`ZeroClawConfig` の Debug も手書きで伏せた。
- トークンは HTTP・WebSocket とも `Authorization` ヘッダーにだけ載せる（URL のクエリに載せない。ureq・tungstenite のエラー文に URL が入ってもトークンは出ない）。テストで、誤ったトークン・接続できない場合のエラー文と Debug 出力にトークンが出ないことを確かめた。
- gateway のエラーの本文は 200 文字で切り、道具の出力などを長く出さない。

### 2.7 gateway の応答を信用しない

- REST の一覧は1件ずつ読み、読めない件は飛ばす（数を `Parsed::skipped` で返す）。項目の欠けは `None`・既定値。
- WebSocket の未知の種類、必須の項目が欠けた既知の種類、JSON でないフレームは `BackendEvent::Unknown { frame_type, raw }` として中身を保持する（状態は変えない）。`history_trimmed`・`safeguard_fallback`・`plan`・`cron_result`・`agent_start`・`agent_end` は `Notice`（形は［ソース］）。
- `done` のトークンが全部 null のとき（claude_cli）は使用量を「不明」（`None`）にする。`usage_by_provider` の全部 0 は偽の値なので使わない［記録］。

## 3. 公開した trait と主な型

| モジュール | 公開したもの |
|---|---|
| `teraclaw_core::backend` | trait `Backend`（`kind`・`capabilities`・`info`・`list_sessions`・`running_sessions`・`session_history`・`abort`・`list_skills`・`list_scheduled_jobs`・`read_config`・`quota`・`search`・`open_chat`）、trait `ChatChannel`（`session_id`・`send_request`・`respond_approval`・`next_event`・`close`）、`BackendError` |
| `teraclaw_core::capability` | `Feature`（18 項目）、`Support`（`Supported`・`Partial{note}`・`Unsupported{note}`）、`Capabilities` |
| `teraclaw_core::event` | `BackendEvent`（`SessionStarted`・`Connected`・`RequestSent`・`Chunk`・`Thinking`・`ToolCallStarted`・`ToolCallFinished`・`ApprovalRequested`・`ApprovalAnswered`・`Completed`・`Error`・`Aborted`・`Notice`・`Unknown`） |
| `teraclaw_core::model` | `SessionId`、`Session`、`Role`、`Message`、`TokenUsage`、`ApprovalRequest`、`ApprovalDecision`、`Skill`、`ScheduledJob`、`ConfigEntry`、`QuotaReport`・`QuotaWindow`、`SearchHit`、`BackendInfo`、`OpenChat`、`AbortOutcome` |
| `teraclaw_core::state` | `SessionState`（動作中・承認待ち・エラー・完了・止めた・待機。形で区別する印つき）、`LiveState`、`LastError`、`effective_state` |
| `teraclaw_core::aggregate` | `SessionRow`、`SortOrder`、`ProjectFilter`、`RowFilter`、`StateCounts`、`Overview`、`build_rows`・`collect_rows`・`filter_rows`・`sort_rows`・`summarize` |
| `teraclaw_core::project` | `Project`、`Assignment`、`ProjectFile`、`ProjectStore`、`StoreError`、`config_dir` |
| `teraclaw_core::{time, secret}` | `Timestamp`（RFC 3339 の読み書き、UTC のマイクロ秒）、`SecretString` |
| `teraclaw_zeroclaw` | `ZeroClawBackend`（`Backend` の実装）、`ZeroClawChat`（`ChatChannel` の実装）、`ZeroClawConfig`、`zeroclaw_capabilities`、`wire`（`decode_frame`・`decode_value`・`decode_client_frame`・`encode_*`・`parse_*`・`interpret_response`・`TESTED_VERSIONS`） |

## 4. 依存の選定

| 用途 | 選んだもの | 理由 |
|---|---|---|
| HTTP | `ureq` 3（Cargo.lock では 3.6.0、`default-features = false`） | 同期で、tokio などのランタイムを持ち込まない。接続先は 127.0.0.1 の平文の HTTP だけなので TLS（rustls）と gzip を外した。reqwest（tokio・hyper）より依存とバイナリが小さい |
| WebSocket | `tungstenite` 0.30（`default-features = false`、`handshake` だけ） | 同期で、ureq と同じくランタイム不要。TLS なし。サーバー側の関数もあり、偽の gateway のテストにも使えた |
| 引数 | 自前（`teraclaw-cli/src/args.rs`） | 引数が少ないので clap を入れない |

計測（この Mac、2026-12-08）: `cargo build --release -p teraclaw-cli` のバイナリ 1,619,424 バイト（約 1.6 MB、strip 後 1.3 MB）。依存は 41 クレート（core だけなら 14）。別の target フォルダでのクリーンビルド 20.6 秒（`-j 4`、user 57.7 秒）。

## 5. テスト

- core の単体テスト 27 件: 時刻、機能、状態機械、集計（並べ替え・絞り込み・件数・最小の偽の gateway）、プロジェクトの保存（往復・検証・壊れたファイル 5 種・新しい版・孤立した対応・フォルダの一致・設定フォルダの決め方）、秘密の伏せ字。一時フォルダは `std::env::temp_dir()` の下に作り、終わったら消す。
- zeroclaw の記録のテスト 21 件（`tests/recordings_rest.rs`・`tests/recordings_ws.rs`）: 記録は `include_str!` で読むだけ（書き換えない）。REST（会話の一覧・動作中・履歴・状態・404・401/403・400・取り消し・status・health・agents・skills・cron）と、WebSocket の全フレーム（`session_start`・`connected`・`chunk`・`tool_call`・`tool_result`・`approval_request`・`done`・`error`・`aborted`）の変換、記録の出来事の列からの状態の再現、未知・欠けたフレームの保持、送信フレームの形が記録と同じこと。
- zeroclaw の偽の gateway のテスト 5 件（`tests/fake_gateway.rs`）: 127.0.0.1 の空きポートに、記録の応答を返す HTTP と、ws_02 の gateway 側を再生する WebSocket を同じポートで立て（`TcpStream::peek` で振り分け）、`ureq`・`tungstenite` の実際の送受信（認証ヘッダー、サブプロトコル、ping への pong、承認の往復、待ち時間切れ、閉じる）を確かめる。
- cli の単体テスト 5 件: 引数の解釈、全角を含む表の桁そろえ。

## 6. 実物の gateway での確認（2026-12-08）

手順: `~/.zeroclaw` を丸ごと（840 KB）`$TMPDIR` に退避し、全 93 ファイルの SHA-256 の一覧を取る → `zeroclaw gateway start`（出力は捨てた）→ 管理トークンで `POST /admin/paircode/new` → `POST /pair` でトークン（シェルの変数にだけ置き、表示しない）→ `teraclaw-cli status`・`sessions`・`sessions --sort project --all`・`--project`・`--json`・誤ったトークン を実行 → gateway を止める → `rsync -a --delete` で復元 → 全 93 ファイルのハッシュが起動前と一致 → 退避のコピーを削除。依頼（モデルを呼ぶ操作）は送っていない。

結果: `status` は `zeroclaw 0.9.0`・状態 ok・エージェント main・機能の表を表示、`sessions` は既存の会話 1 件（待機、未分類）を表示し、一時フォルダの `projects.json` で割り当てた後はプロジェクト名が出た。誤ったトークンは「認証に失敗した」で終了コード 1。起動で変わったファイル（`config.toml`・`devices.db`・`gateway-admin.token`・`brain.db-shm/-wal`・`runtime-trace.jsonl`）は復元で元に戻った。

## 7. 決めきれなかった点

1. **trait を同期にしたこと**: GPUI は独自の実行器を持つため、S2 で「接続ごとにスレッド＋チャンネル」で包むか、async の trait（ランタイム非依存の `Future`）に替えるかを決める。会話を数十本同時に開くならスレッドの数が問題になりうる［推測］。
2. **承認待ちの解除の規則**: `tool_call`・本文が来たら未回答の要求を全部消す。ZeroClaw は1つずつ承認を求めるので成り立つが、並列に承認を求める gateway（Hermes など）では `request_id` と `tool_call` を結ぶ手段が要る。
3. **エラーの扱い**: `error` はすべて「エラー」の状態にした。`EMPTY_CONTENT` のようにターンと無関係な誤りを分けるかは、画面の表示を作るとき（S2・S3）に決める。
4. **REST だけで見た状態**: 接続していない会話は「待機」か「動作中」しか分からない（完了・止めた・承認待ち・エラーは接続中だけ）。最後の発言が assistant なら「完了」とみなす案は、会話ごとに履歴を取る N 回の問い合わせが要るので入れていない。
5. **対応のキー**: `(backend, session_id)`。同じ種類の gateway を2つ併用すると衝突しうる（gateway の実体の ID を足すか、S2 以降で判断）。
6. **gateway の版の照合**: 対応表に無い版は警告だけにした（PLAN §4.1 は「止める」）。読み取りだけの CLI では止めない方が使いやすいと判断。GUI での扱いは S2 で決める。
7. **時刻の表示**: タイムゾーンの情報を持たないので UTC で表示している。現地時刻は GUI で OS の機能を使って出す。
8. **トークンの保管**: 利用者に確認中のため実装していない（環境変数だけ）。
9. **https**: TLS を外したので `http://` だけ。リモート（S8）では `ureq` の `rustls` と `tungstenite` の TLS を足す（サイズが増える）。

## 8. 残した作業

- PLAN.md の更新（§7.3 の状態、§8.2・§8.4 の S1、§10、§11.2 のバイナリサイズ、§12 の気づき）、版の引き上げ（v0.3.0）、commit・push（指揮役）。
- Hermes の記録と Hermes のアダプター（PLAN §4.1 の「両方の記録で窓口を回す」は ZeroClaw だけで行った。Hermes の記録は S0 で取っていない）。
- 実物の gateway での WebSocket の送受信（依頼・承認）: モデルを呼ぶため行っていない。偽の gateway（記録の再生）でだけ確かめた。
- SSE（`/api/events`）の購読、スキルの本文（`workspace/read`）、cron の実行履歴、会話の名前の変更・削除（書き換える API は対象外）。
- `cwd` による会話の自動の割り当て（`project_for_folder` はある。会話を開く画面で使う）。
- PLAN §8.6 の「観測イベントの `session_id`・サブエージェントの進み具合（S1 で調べる）」は調べていない。
- `/api/config/list` と cron のジョブの形は［ソース］から作った（実物は未記録）。

## 9. 他のプロジェクトにも役立つ気づき

- 記録した応答を返す偽のサーバーを、HTTP と WebSocket を同じポートで（`TcpStream::peek` で振り分けて）立てれば、本物のサーバーもモデルも使わずに、クライアントの実際の送受信（認証ヘッダー・ping/pong・待ち時間切れ）までテストできる。
- `ureq`（TLS・gzip なし）と `tungstenite`（TLS なし）なら、非同期ランタイムなしで REST＋WebSocket の CLI が約 1.6 MB・依存 41 クレート・クリーンビルド約 20 秒に収まる。
- gateway が使用量を「全部 0」で返すことがある（claude_cli の `usage_by_provider`）。0 と不明を区別し、上位の項目が null なら不明として扱う。
- 外部のツールの設定フォルダを試験で使うときは、丸ごと退避＋全ファイルの SHA-256 の一覧 → 終わったら `rsync -a --delete` で復元 → 一覧の一致を確かめる、とすると、WAL・共有メモリのファイルの消滅まで含めて元に戻ったことを示せる。
