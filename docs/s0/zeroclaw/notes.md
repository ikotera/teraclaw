# ZeroClaw gateway の API 記録（teraclaw S0）

- 記録日: 2026-12-08（JST）。対象: ZeroClaw フォーク `ikotera-v0.6.0` 相当のバイナリ（`zeroclaw 0.9.0 (ikotera-v0.6.0)`、`~/.local/bin/zeroclaw`）。ソースは `~/Github/zeroclaw`（`crates/zeroclaw-gateway/`）
- 実機の記録はすべて `recordings/`、スクリプトは `probe/zc_probe.py`（`python3 -I` で実行、標準ライブラリのみ。WebSocket は最小の RFC 6455 クライアントを内蔵）
- 表記: **［ソース］**＝コードを読んで確かめた（行は `lib.rs` などの `crates/zeroclaw-gateway/src/` 内）。**［実機］**＝実際に接続して確かめた（記録ファイル名を併記）。**［未確認］**・**［推測］**は文字どおり
- 注意: 利用者の個人的な内容（メモリー・会話の本文）は `<本文は伏せた: N文字>` に置換してある。秘密（ペアリングコード・ベアラートークン・管理トークン）は `<REDACTED>`

## 1. 接続の手順（実機で確認）

前提: gateway は `zeroclaw gateway start`（`127.0.0.1:42617`）。設定は `require_pairing = true`（`/health` の `require_pairing`）。

1. **到達確認**: `GET /health`（認証不要）→ `{"status":"ok","paired":true,"require_pairing":true,"runtime":{pid,uptime_seconds,components{gateway{status,...}}}}`［実機 `rest_00`/`rest_10`］。`paired` は「ペア済みの端末が1台以上ある」の意味
2. **ペアリングコードを得る**（3通り。いずれも一度きりのコード）:
   - gateway 起動時の標準出力（初回のみ。既にペア済みなら出ない）
   - `zeroclaw gateway get-paircode [--new]`（CLI。内部は下の `/admin/paircode*`）
   - `POST /admin/paircode/new`（ヘッダー `x-zeroclaw-admin-token: <~/.zeroclaw/data/gateway-admin.token の中身>`、localhost 限定）→ `{"success":true,"pairing_required":true,"pairing_code":"<6桁>","message":...}`［実機 `rest_03`］。`GET /admin/paircode` は新規発行なしで現在のコードを返す（既にペア済みなら `pairing_code:null`）［ソース `lib.rs:5719`、`5782`］。`?rotate=all` は全トークンを失効させる（危険）［ソース］。**管理トークンは gateway を起動するたびに作り直される**（実機で、起動前後でファイルの中身が変わった）。teraclaw は「ファイルを読む」前提だと同一ホスト・同一ユーザーに限られる
3. **トークンを得る**: `POST /pair` にヘッダー `X-Pairing-Code: <コード>` → `{"paired":true,"persisted":true,"token":"<ベアラートークン>","message":...}`［実機 `rest_04`］。トークンは `config.toml` の `[gateway] paired_tokens`（`enc2:` で暗号化）と `data/devices.db` に保存される。誤ったコードは 403［実機 `rest_02`］、試行回数に制限あり（429、`retry_after` 付き）［ソース `lib.rs:3371`〜］。
   - Web 管理画面は `POST /api/pair`（拡張版。本文 `{"code":..., "device_name":...}` 系で端末名を登録できる）を使う［ソース `api_pairing.rs:439` 付近、`web/src/lib/api.ts:370`。実機では未実行（トークンを増やさないため `/pair` のみ使用）］
4. **以降の認証**: REST は `Authorization: Bearer <token>`。WebSocket は下記3方式のどれか（優先順）［ソース `ws.rs:121`、実機 `ws_05_handshakes.json`］:
   1. `Authorization: Bearer <token>` ヘッダー［実機OK］
   2. `Sec-WebSocket-Protocol: zeroclaw.v1, bearer.<token>`（ブラウザー向け。gateway は `zeroclaw.v1` をエコーする）［実機OK］
   3. `?token=<token>` クエリ［実機OK］
   - トークン無しは 401（本文はプレーンテキスト）［実機］
5. **会話を開く**: `GET /ws/chat?agent=<別名>[&session_id=<ID>][&name=<表示名>][&cwd=<作業フォルダ>]`。`agent` は必須（無い／未知は 400）。`session_id` を省略すると gateway が UUID を採番し、`session_start` で返す

teraclaw のトークンの保管: 初回ペアリングの後はトークンだけを OS のキーチェーン等に保存する。コードは使い捨て。トークンは失効しない（`DELETE /api/devices/{id}` か `rotate` で失効）［ソース］。

## 2. REST エンドポイント一覧

認証欄: 「要」＝`Authorization: Bearer`（`api.rs:114` の `require_auth`）。`openapi.json` は一部しか載せておらず、`security` 欄は信頼できない（実機で確認）。実機欄が「✓」のものは `recordings/` に実物あり（読み取りのみ。書き込み系は呼んでいない）。

ルート定義は `lib.rs:2589`〜`2935`（設定系は `lib.rs:944`〜`1030` の `config_admin_router`）。

### 2.1 teraclaw が使う想定のもの

| メソッド・パス | 認証 | 要求／応答（要点） | 定義 | 実機 |
|---|---|---|---|---|
| GET `/health` | 不要 | `{status,paired,require_pairing,runtime{pid,uptime_seconds,components}}` | `lib.rs:3313` | ✓ rest_00,10 |
| GET `/api/health` | 要 | 同様のヘルス（認証付き） | `api.rs:1978` | ✓ rest_11 |
| GET `/api/status[?agent=別名]` | 要 | `{version:"0.9.0",model_provider,model,temperature,uptime_seconds,daemon_started_at,gateway_port,locale,memory_backend,paired,channels{},nodes{},health{},agent_alias,process{rss_bytes,system_ram_total_bytes,cpu_percent,num_cpus},check_updates,allow_self_upgrade,restart_mode,restart_hint}`。`agent` 無しだと `model` が空 | `api.rs:398`、`dashboard_core.rs:1783` | ✓ rest_12,13 |
| GET `/api/agents/available` | 要 | `{agents:[{alias,enabled}]}` | `dashboard_core.rs:1802` | ✓ rest_14 |
| GET `/api/version/check` | 要 | `{current_version,latest_version,is_newer,release_url,release_notes}`（GitHub へ問い合わせ。約 0.7 秒） | `version.rs` | ✓ rest_15 |
| GET `/api/sessions` | 要 | `{sessions:[{session_id,session_key("gw_"+id),created_at,last_activity,message_count,agent_alias,channel_id,name?}]}`（新しい順） | `api.rs:1995` | ✓ rest_16,50 |
| GET `/api/sessions/running` | 要 | `{sessions:[{session_id,created_at,last_activity,message_count}]}` | `api.rs:2373` | ✓ rest_17 |
| GET `/api/sessions/{id}/messages` | 要 | `{session_id,messages:[{role,content,created_at}],session_persistence}`。`id` は表示 ID でも `gw_` 付きでも可 | `api.rs:2111` | ✓ rest_51,53,55 |
| GET `/api/sessions/{id}/state` | 要 | `{session_id,state:"idle"|"running",turn_id?,turn_started_at?}`。不明な ID は 404 `{"error":"Session not found"}` | `api.rs:2407` | ✓ rest_52,54,61 |
| POST `/api/sessions/{id}/abort` | 要 | 本文なし → `{"status":"aborted"}`（実行中の依頼がある）／`{"status":"no_active_response"}` | `api.rs:2454` | ✓ ws_03_…_abort_http |
| PUT `/api/sessions/{id}` | 要 | 名前の変更（本文 `{name}` と推測） | `api.rs:2324` | 未実行（書き込み） |
| DELETE `/api/sessions/{id}` | 要 | 会話の削除 | `api.rs:2241` | 未実行（書き込み） |
| POST `/api/sessions/{id}/messages` | 要 | `{content}` → 会話に assistant の通知メッセージを追記し、SSE に `{"type":"message","role":"assistant","source":"api",...}` を流す | `api.rs:2151` | 未実行（書き込み） |
| GET `/api/events` | 要 | SSE（`text/event-stream`）。下記 §3.3 | `sse.rs` | ✓ sse_01 |
| GET `/api/events/history` | 要 | `{events:[...]}`（直近のイベントのバッファ） | `sse.rs` | ✓ rest_32（空） |
| GET `/api/cost` | 要 | `{budget{daily_limit_usd,monthly_limit_usd,tracking,warn_at_percent},cost{daily_cost_usd,monthly_cost_usd,total_tokens,request_count,by_agent,by_model,...}}`。**claude_cli では常に 0**（§5） | `api.rs:1390` | ✓ rest_24,56 |
| GET `/api/agents/{alias}/skills` | 要 | `{agent,skills:[{name,description,origin:"built-in"|"workspace"|"open-skills"|plugin|bundle,editable}],dropped:[...]}`。**本文（SKILL.md の中身）は返さない** | `api_skills.rs:135` | ✓ rest_26,58 |
| GET `/api/agents/{alias}/workspace/list[?path=]` | 要 | `{path,entries:[{name,kind:"dir"|"file",size?,protected?}]}`。スキルは `path=skills` 配下に `<名前>/SKILL.md` | `api_browse.rs` | ✓ rest_35,59 |
| GET `/api/agents/{alias}/workspace/read?path=` | 要 | ファイルの中身（スキルの本文を読む手段）［形は未確認］ | `api_browse.rs` | 未実行（スキルが無かったため） |
| GET `/api/cron` | 要 | `{jobs:[...]}`（今は空。ジョブの形は未確認） | `api.rs:538` | ✓ rest_21 |
| GET `/api/cron/settings` | 要 | `{catch_up_on_startup,enabled,max_run_history}` | `lib.rs:2734` | ✓ rest_22 |
| GET `/api/cron/{id}/runs` | 要 | 実行履歴。不明な ID は 404 | `api.rs:707` | ✓ rest_63（404） |
| POST `/api/cron` | 要 | `{agent,name?,schedule,tz?,command?,job_type?,prompt?,delivery?,session_target?("isolated"|"main"),model?,allowed_tools?,delete_after_run?,uses_memory?,shell_output_format?}` | `api.rs:194,558` | 未実行（書き込み） |
| PATCH/DELETE `/api/cron/{id}`、POST `/api/cron/{id}/run` | 要 | 変更・削除・手動実行（同期。長時間タイムアウト版のルート） | `api.rs`、`lib.rs:2910` | 未実行 |
| GET `/api/memory[?query=&category=&since=&until=]` | 要 | `{entries:[{id,key,content,category:"core"|"conversation"|...,importance,pinned,timestamp,agent_alias,session_id,namespace,...}]}` | `api.rs:1196` | ✓ rest_23,57（本文は伏せた） |
| POST `/api/memory`、DELETE `/api/memory/{key}` | 要 | 保存・削除 | `api.rs` | 未実行（書き込み） |
| GET `/api/tools` | 要 | `{tools:[{name,description,parameters(JSON Schema),output?}]}`（約 55 KB） | `api.rs:499` | ✓ rest_20 |
| GET `/api/config`（OPTIONS で JSON Schema）、GET `/api/config/list`、GET/PUT/DELETE `/api/config/prop?path=`、PATCH `/api/config`（RFC 6902） | 要（`config_route_auth`） | 設定の読み書き。秘密は値を返さず `{secret:true,populated:bool}` | `api_config.rs`、`lib.rs:944`〜 | 未実行（設定は読まない方針。`/api/config/status`・`/sections` のみ ✓ rest_33,34） |
| GET `/api/personality?agent=別名`、GET/PUT `/api/personality/{file}?agent=` | 要 | ペルソナ md の一覧（`{files:[{filename,exists,size,mtime_ms}],max_chars}`）・読み書き。`agent` 必須（無いと 400） | `api_personality.rs` | ✓ rest_36（400）,60 |
| GET `/api/devices`、DELETE `/api/devices/{id}`、POST `/api/devices/{id}/token/rotate` | 要 | `{count,current_device_id,devices:[{id,name,device_type,ip_address,paired_at,last_seen}]}` | `api_pairing.rs` | ✓ rest_25 |

### 2.2 その他（ソースで存在を確認。teraclaw では当面使わない）

| パス | 内容 |
|---|---|
| POST `/webhook` | 単発の依頼 `{"message":"..."}`（長時間タイムアウト）。SSE 返しあり。`lib.rs:4140` |
| POST `/api/upload` | 画像のアップロード（multipart、`api_upload.rs`） |
| `/api/sops*`、`/ws/sops/runs` | SOP（手順書）の作成・実行・承認 |
| GET `/api/integrations`、`/api/cli-tools`、`/api/channels`、`/api/plugins`、`/api/tuis`、`/api/doctor`、`/api/logs`、`/api/canvas*`、`/ws/canvas/{id}`、`/ws/nodes`、`/acp`、`/a2a/*`、`/metrics`、`/api/openapi.json`、`/api/docs` | 周辺機能。実機で GET を記録（rest_28〜40）。`/api/logs?limit=N` は構造化ログ（`{events:[...]}`、パスなどを含む） |
| `/api/skills/bundles*` | スキルの「バンドル」（外部定義の束）の一覧・作成・読み書き・削除。バンドルが無い今は空（rest_27）。**エージェント自身のスキルはここではなく workspace 配下** |
| `/api/browse*` | `shared/` フォルダの閲覧・作成・削除 |
| `/api/agents/{alias}/workspace/{path,move,mkdir}` | ワークスペースのファイル操作（DELETE/POST） |
| `/api/pairing/initiate`、`/api/pair`、`/api/oidc/*`、`/api/auth/*`、`/api/webauthn/*` | ペアリング拡張・OIDC・WebAuthn（ダッシュボード用） |
| POST `/admin/shutdown`・`/admin/reload`、`/admin/sop/*` | localhost 限定の管理 |
| POST `/api/version/upgrade`、`/api/quickstart/*`、`/api/config/init`・`migrate`・`map-key` など | 状態を書き換える（呼ばない） |

## 3. WebSocket `/ws/chat`（実機の記録: `ws_01`〜`ws_06`）

接続は §1。1つの接続＝1つの会話（`session_id`）。定義: `ws.rs:158`（ハンドシェイク）、`ws.rs:598`（`handle_socket`）、`ws.rs:1905`（`process_chat_message`）。記録の各行は `{t: 接続からの秒, dir: send|recv|recv_ctrl|note, frame: ...}`。

### 3.1 クライアント → gateway

| `type` | フィールド | 意味・備考 |
|---|---|---|
| `connect`（省略可） | `device_name?`、`capabilities?`、`session_id?`（記憶の ID の上書き）、`cwd?`（別名 `workspaceDir`） | 最初のフレームにだけ有効。`cwd` はここかクエリで渡す。応答 `connected`。**省略して最初に `message` を送っても動く**［ソース `ws.rs:954`］ |
| `message` | `content`（空は `EMPTY_CONTENT`） | 依頼。**実行中に送ると「ステアリング」入力として実行中のターンに差し込まれる**（キューが満杯なら `STEERING_QUEUE_FULL`）［ソース `ws.rs:2186`〜、実機未確認］ |
| `approval_response` | `request_id`、`decision: "approve"|"always"|"deny"` | 承認の要求への返事［実機 ws_02］。`always` は以後その道具を自動承認（持続の範囲は未確認） |
| ping/pong（WebSocket の制御フレーム） | | gateway は 30 秒ごとに ping を送る［実機 `recv_ctrl opcode 9`］。クライアントは pong を返す |
| 取り消し | **WebSocket のフレームには無い**。別の HTTP で `POST /api/sessions/{session_id}/abort` | 実機 ws_03 |

### 3.2 gateway → クライアント

| `type` | フィールド | 発生のタイミング・備考 |
|---|---|---|
| `session_start` | `session_id`、`resumed:bool`、`message_count`、`name?` | 接続直後（最初のフレーム）［実機 全て］。既存 ID なら `resumed:true`＋保存済みの件数［ws_04: `message_count:8`］ |
| `connected` | `message` | `connect` フレームへの応答［実機］ |
| `chunk` | `content` | 応答の本文。**フォークの `claude_cli` は逐次の流し込みをしないため、1ターン（道具の呼び出しの後の最終回答）につき1個の大きなチャンクが、完了の直前に届く**［実機: 全記録。ソース `claude_cli.rs` に `stream_chat` 無し］。他の提供元（API 方式）なら細かく来るはず［推測］ |
| `thinking` | `content` | 思考の流れ。claude_cli では来なかった［実機］ |
| `tool_call` | `id`、`name`、`args` | 道具の呼び出しの開始（実行の直前）。**承認が要る道具では `approval_request` の後**（承認後に `args` へ `approved:true` が入る）［ws_02］ |
| `tool_result` | `id`、`name`、`output`（文字列） | 結果。`id` で `tool_call` と対応。**道具の実行時間・成功/失敗の別は無い**（失敗は `output` の文言）。SSE には `duration_ms`・`success` がある（§3.3） |
| `approval_request` | `request_id`、`tool`、`arguments_summary`（例 `"approved: false, command: ls | head -3"`）、`timeout_secs`（120） | 承認が要る道具の実行前［ws_01,02,03］。**`tool_call` より先に来る**。未回答のまま 120 秒で自動拒否され、`tool_result` に「Tool call not executed: 'shell' requires approval and no operator decision was available…」が入り、エージェントは別の手段に切り替える［ws_01 の 6.2 秒→126 秒］。引数は秘密を伏せた要約のみ（全文は `tool_call` の後） |
| `plan` | `entries` | 計画（内容は未確認。claude_cli では来なかった） |
| `history_trimmed` | `dropped_messages`、`dropped_turns`、`kept_turns`、`reason`、`token_budget?`、`tokens_before?`、`tokens_after?`、…`unsatisfiable_floor?` | 履歴を切り詰めたとき（再接続時の復元でも） | 
| `safeguard_fallback` | `fallback_kind`、`requested_model`、`served_model` | モデルが代替に切り替わったとき［ソース］ |
| `done` | `full_response`、`input_tokens`、`output_tokens`、`tokens_used`、`cost_usd`（いずれも **claude_cli では null**）、`model`("sonnet")、`provider`/`provider_ref`("claude_cli.default")、`max_context_tokens`(32000 ← 設定の 200000 ではない)、`model_context_window`(200000)、`last_input_tokens`、`last_serving_model`、`usage_by_provider:[{provider_ref,model,input_tokens,output_tokens,cached_input_tokens,cost_usd}]`（全部 0） | 1ターンの完了。**完了は `done` のみ。`full_response` に最終本文が入る**［実機］ |
| `aborted` | なし | 取り消し成功［ws_03］。`done` は来ない |
| `error` | `message`、`code?` | `code`: `INVALID_CWD`、`INVALID_JSON`、`EMPTY_CONTENT`、`UNKNOWN_MESSAGE_TYPE`、`INVALID_APPROVAL_RESPONSE`、`AGENT_INIT_FAILED`（直後に close 1011）、`AGENT_NOT_DISPATCHABLE`、`AGENT_LIFECYCLE_UNAVAILABLE`、`SESSION_RESTORE_UNAVAILABLE`、`SESSION_QUEUE_FULL`、`SESSION_QUEUE_TIMEOUT`、`STEERING_QUEUE_FULL`、`STEERING_CLOSED`、`NEEDS_ONBOARDING`［ソース `ws.rs` 各所、実機は `INVALID_CWD`・first フレームの型違い（`code` 無し）のみ ws_05］。`INVALID_CWD` は接続した直後に送られ gateway が閉じる |
| cron の結果など | `cron_result` 等（`session_id` が一致するもの、または `cron_result`） | 同じ接続に流れる共有の通知［ソース `ws.rs:1822`］。実機未確認 |
| ターン後のスキル見直しの通知 | **存在しない**（§5） | |

### 3.3 SSE `GET /api/events`（実機 `sse_01_during_turn.jsonl`）

`data: {...}` の行が流れる。大きく2種類:

- **観測イベント**（`source:"observability"`）: `agent_start`・`llm_request`・`tool_call_start`・`tool_call`（`tool`、`duration_ms`、`success`）… いずれも `agent_alias`、`channel:"wss"`、`turn_id`、`timestamp`。**`session_id` は無い**（`turn_id` のみ）。WebSocket のフレームの `id`・`session_id` との対応は取れない［実機。`agent_start` の `turn_id` は gateway 内で採番されるが WebSocket には出ない］
- **構造化ログ**（`@timestamp`、`event{action,category,outcome}`、`message`、`attributes`、`zeroclaw{...}`）: ほぼすべての内部ログが流れる（量が多い。130 秒で 33 行）。道具の出力全文（`attributes.output`）を含むため、そのまま画面へ出さない
- `agent_start`（`{type, model_provider, model}`、source なし）は WebSocket 側の共有通知。**`agent_end` は取り消し時のみ確認**（ソース `ws.rs:2407`）。通常完了の `agent_end` は 130 秒の記録に現れなかった（未確認）

## 4. 実機での挙動の記録（要点）

| 項目 | 結果 |
|---|---|
| 「1+1 は？一言で」 | 4.3 秒で `chunk`("2です。")→`done`。道具なし［ws_01］ |
| 2回目（同じ接続）「ファイルを3つ挙げて」 | `shell` の `approval_request` が出た（承認しないまま）→ 120 秒で自動拒否 → `glob_search` に切り替えて回答（計 133 秒）［ws_01］ |
| 承認して実行 | `approval_request` → `approval_response approve` → `tool_call`(`approved:true`) → `tool_result` → `chunk` → `done`、計 6.7 秒［ws_02］ |
| 取り消し | 承認待ちの間に `POST /api/sessions/{id}/abort` → `{"status":"aborted"}`、**1 ms 後に WebSocket へ `aborted`**。会話は idle に戻る。履歴には中断のメモが入る［ws_03、rest_53,54］ |
| 再接続（`?session_id=既存`） | `session_start{resumed:true,message_count:8}`。履歴は gateway が保持しており、再接続したクライアントは `GET /api/sessions/{id}/messages` で再取得する［ws_04］。**実行中のターンへ再接続して続きの流し込みを受ける手段は無い**（クライアントが切れてもターンは最後まで走って保存される［ソース `ws.rs:1899` のコメント、`detach_mid_turn` は `ws.rs:1705`］。承認待ちは即「拒否」扱い［ソース `detach_mid_turn`］） |
| 作業フォルダ（`cwd`） | `?cwd=/Users/.../teraclaw` で `glob_search` が teraclaw の `*.md` を返した［ws_06］。存在しないフォルダは `INVALID_CWD`［ws_05］。ゲートウェイ側は `canonicalize` するだけで、許可フォルダの制限は無い（道具のサンドボックス `workspace_only` がその `cwd` を根にする）［ソース `ws.rs:1384`］ |
| 複数の道具の呼び出し | 1ターンに `glob_search` → `file_read`×2（並列）→ `chunk` → `done`、6.4 秒［ws_06］ |
| 接続しただけの会話 | **接続（`session_start`）の時点で会話が作られ、`/api/sessions` に `message_count:0` で並ぶ**。依頼を送らない接続も会話一覧を汚す［rest_50］。アダプターは「最初の依頼まで会話を作らない」か、空の会話を一覧から除くか、削除（`DELETE`）で掃除する |

## 5. teraclaw の共通の窓口との対応表

凡例: ◎＝gateway でそのまま取れる／○＝取れるが加工・追加の呼び出しが要る／△＝一部／×＝取れない／要追加＝フォーク側（gateway）に追加が要る

| 窓口の項目 | 判定 | 取り方・根拠 | 要追加の内容 |
|---|---|---|---|
| プロジェクト（フォルダ単位の管理） | **×（teraclaw 側で持つ）** | gateway に「プロジェクト」の概念は無い。会話は `agent_alias` に紐づき、作業フォルダ（`cwd`）は接続時にクエリ／`connect` で渡すだけで、**会話に保存されず `/api/sessions` にも出ない**（`GET /api/sessions` の項目に `cwd` が無い。rest_16,50） | 要追加: 会話の作成時に `cwd` を保存して一覧・`session_start` に返す。当面は teraclaw が `session_id → cwd` を自前の DB で持つ（再接続時に同じ `cwd` を渡す必要がある） |
| 会話の一覧 | ◎ | `GET /api/sessions`（`session_id,name?,created_at,last_activity,message_count,agent_alias`） | 空の会話の除外（§4）。`name` は `?name=` で設定可能だが、**今回の記録では一覧に `name` が出なかった**（`probe-s0-1` を渡したが `rest_50` に無い。`session_start` には返った）→ 再現条件は未確認 |
| 会話の履歴（再開） | ○ | `GET /api/sessions/{id}/messages` は `role`（user/assistant）と本文のみ。**道具の呼び出し・結果は含まれない**。user の本文には記憶の文脈などが前置きされて長くなる（実測: 依頼 19 文字が 72 文字）。`created_at` は全件が同時刻（保存時刻） | 要追加（任意）: 道具の呼び出し・結果・時刻を履歴に含める／前置きの除去 |
| 状態（動作中・承認待ち・エラー・完了） | △ | 動作中/idle は `GET /api/sessions/{id}/state`・`/running`。接続中のクライアントは `approval_request`（承認待ち）・`error`・`done` から自分で組み立てられる。**承認待ちを別の接続や再起動後に知る手段は無い**（`state` は running のまま）。エラーは `error` フレーム | 要追加（任意）: `state` に `awaiting_approval`、最後のエラーの保持 |
| 流し込み（チャンク） | △ | `chunk` はあるが claude_cli では**1ターン1個**（逐次でない） | 要追加: `claude_cli` の `--include-partial-messages` 対応など（本家の他提供元は逐次の見込み［推測］） |
| 道具の呼び出し | ◎ | `tool_call`＋`tool_result`（`id` で対応）。開始・結果は取れる | 実行時間・成功/失敗は WebSocket に無い（SSE の観測イベントにはあるが `id`/`session_id` が無く対応づけにくい）→ 要追加（任意） |
| 承認 | ◎ | `approval_request`／`approval_response`（`approve`・`always`・`deny`）。120 秒で自動拒否。承認は WebSocket 接続に紐づく（切れると拒否） | 別の端末から承認する経路は無い（要追加: 承認の REST） |
| 取り消し | ◎ | `POST /api/sessions/{id}/abort` → `aborted` フレーム。承認待ち中でも効く | 実行中の `claude` 子プロセスが即座に止まるか（資源が残らないか）は未確認 |
| スキル（一覧） | ◎ | `GET /api/agents/{alias}/skills`（名前・説明・出自・編集可否） | |
| スキル（中身・履歴・変更の通知） | △ | 中身は `GET /api/agents/{alias}/workspace/read?path=skills/<名前>/SKILL.md`（［未確認: 実機ではスキルが無く未実行］）。変更前の版 `skills/.history/` は `workspace/list` で見えるはず［推測］。**スキルが作られた・直された通知は無い**（§3.2。見直しの要約は gateway の標準出力・ログのみ。`~/Github/zeroclaw/PLAN.md` R-004 も同じ記述） | 要追加: スキル変更のイベント（WebSocket または SSE へ `skill_changed{name,action,summary}`）、見直しの要約の送出 |
| 定期実行（cron） | ◎ | `GET/POST /api/cron`、`PATCH/DELETE /api/cron/{id}`、`POST /api/cron/{id}/run`、`GET /api/cron/{id}/runs`、`/api/cron/settings` | ジョブの JSON の形は未確認（今は空）。結果は `cron_result` として会話の WebSocket/SSE に流れる［ソース］ |
| 設定 | ◎（読み取り）／書き込みは任意 | `GET /api/config/list`、`/api/config/prop?path=`、`PATCH /api/config`（JSON Patch）。秘密は値を返さない。OPTIONS `/api/config` で JSON Schema | GUI から設定を書く場合は書き込み後の再読み込み（`/api/config/reload-status`）の確認が必要 |
| 枠の残量・トークン・費用 | **×・要追加** | `GET /api/cost` は `claude_cli` では常に 0（`request_count:0, total_tokens:0`）、`done` のトークンも null（`usage_by_provider` は全部 0）。原因: `claude_cli.rs:56`「`ChatResponse.usage` is `None` because the default `chat` drops usage」。`protocol.rs` は `result.usage` を解析できる一方、`rate_limit_event`（Claude Max の枠の残量が入る）は読み捨てている（`protocol.rs:244`） | 要追加: `claude_cli` の使用量を `ChatResponse.usage` へ通す、`rate_limit_event` を拾って `done` か新しい REST（例 `/api/quota`）に出す。それまで teraclaw は Claude Max の枠を gateway からは得られない（`claude` CLI のログ・別の手段は未調査） |
| 全文検索 | **×** | 会話・メモリーを横断検索する REST は無い。`GET /api/memory?query=` は記憶の検索（会話の全文ではない）。内部の SQLite（`sessions.db` の `sessions_fts`）にはあるが公開されていない［`sessions.db` の表名から確認。REST は未発見］ | 要追加: `/api/sessions/search?q=`。当面は teraclaw 側で履歴を取り込んで索引する |
| 複数の会話の同時実行 | ◎ | 接続ごとに別の会話・別のエージェント実体。**同一会話内は直列**（セッションのキュー。`SESSION_QUEUE_FULL`/`TIMEOUT`）。別会話は並列（HANDOFF の実測: 3 会話同時でピーク約 26 MB） | 実機での並列実行は今回未実施［ソース＋既存の計測］ |
| 再接続時の会話の再開 | ◎（履歴）／×（実行中ターンの続き） | §4 | 実行中の再接続の続きは要追加（イベントの再送） |
| API の版の確かめ方 | △ | `GET /api/status` の `version`（`0.9.0`＝本家と同じ番号）と `zeroclaw --version` の括弧（`ikotera-v0.6.0`）。**フォークの版は REST には出ない**。WebSocket のサブプロトコルは `zeroclaw.v1`（版の交渉は無し）。`GET /api/openapi.json` に info.version があるが全 API を網羅しない | 要追加: `/api/status` に `fork_version`（`ikotera-v...`） |

## 6. 制限と落とし穴

1. **承認が最大のつまずき**: 既定の `balanced` では `shell` が承認制。WebSocket に GUI が繋がっていないと 120 秒待って自動拒否される（実測: 依頼が 133 秒かかった）。GUI は `approval_request` を必ず画面へ出すこと。`approval_request` は `tool_call` より先に来て、`arguments_summary` は文字列（`approved: false, command: ...`）
2. **`chunk` は逐次ではない**（claude_cli）。GUI は「待っている」表示を `tool_call` などで出し続ける設計にする。`done.full_response` が最終本文
3. **トークン・費用・枠が取れない**（上記）。`max_context_tokens` は 32000 と出るが設定は 200000（`model_context_window` が正）
4. **接続だけで会話が作られる**（空の会話が一覧に溜まる）。**会話に `cwd` が保存されない**
5. **SSE のイベントに `session_id` が無い**（観測イベントは `turn_id`）。複数会話の混在時は WebSocket のフレームを正とし、SSE は補助にする
6. **管理トークンは起動ごとに変わる**。ペアリングコードを teraclaw が自動で得るには、同一ユーザーで `data/gateway-admin.token` を読む（または CLI `zeroclaw gateway get-paircode --new`）必要がある。リモートからは不可（localhost 限定）
7. `GET /api/sessions` は `agent_alias` か `channel_id` の無い古い会話を出さない（孤児扱い）
8. ステアリング（実行中の `message`）の仕様は実機未確認。誤って送ると実行中のターンに差し込まれる
9. 閉じた接続の後もターンは最後まで走り、保存される（ソース）。GUI を閉じても依頼は止まらない。止めるなら `abort`
10. 本家の設定の保存（`/pair` など）は `config.toml` を書き換える。テストで増えた端末は `DELETE /api/devices/{id}` で消せる（今回は設定ファイルを退避→復元で戻した）
11. `/api/openapi.json` は一部のルートだけ（`/api/sessions*`、`/api/cron*` などが載っていない）。**一覧の正本はソース（`lib.rs:2589`〜）**
12. ログ系（`/api/logs`、SSE のログ）に道具の出力全文・パスが載る。画面へ出す前に取捨する

## 7. 確かめていないこと

- `/api/pair`（拡張版）の本文の形、`rotate`、`DELETE /api/devices/{id}`（トークンを増減させる操作は避けた）
- スキルの本文の読み方（`workspace/read` の応答の形）、スキルが自動で作られたときの通知。**今回の依頼ではスキルの見直しは発火せず、`~/.zeroclaw` のスキルも変わらなかった**（3 ラウンド以上の道具の使用でも未発火。条件の詳細は未調査）
- `thinking`・`plan`・`history_trimmed`・`safeguard_fallback`・`cron_result` の実フレーム（claude_cli では起きなかった）。形はソースから
- 取り消し後の `claude` 子プロセスの終了、ステアリング、cron ジョブの実物、複数会話の同時実行（実機）、Web 管理画面（`~/Library/Application Support/zeroclaw/web/dist`）の動作
- 依頼の回数: 実機で 4 回（1+1／ファイル列挙（承認待ち）／シェル承認あり／承認待ちで取り消し）＋ 1 回（cwd 指定の複数道具）。Claude Max の枠を使った
