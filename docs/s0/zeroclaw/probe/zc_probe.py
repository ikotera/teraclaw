#!/usr/bin/env python3
"""ZeroClaw gateway の API 記録用プローブ（標準ライブラリのみ。`python3 -I zc_probe.py <サブコマンド>` で実行）。

サブコマンド:
  pair                 管理トークンでペアリングコードを発行し /pair でベアラートークンを得る（トークンは scratch に保存、記録には残さない）
  rest                 読み取り専用の REST を記録する
  ws NAME PROMPT...    /ws/chat に接続し、依頼を送って全フレームを JSON Lines に記録する
  ws-abort NAME PROMPT 依頼の途中で POST /api/sessions/{id}/abort を呼ぶ

記録先: ../recordings/。秘密は保存前に <REDACTED> に置き換える。
"""
import base64, hashlib, json, os, re, socket, struct, sys, time, urllib.request, urllib.error

HOST, PORT = "127.0.0.1", 42617
BASE = f"http://{HOST}:{PORT}"
HERE = os.path.dirname(os.path.abspath(__file__))
REC = os.path.normpath(os.path.join(HERE, "..", "recordings"))
SCRATCH = os.path.expanduser("~/.hermes/cache/scratch")
TOKEN_FILE = os.path.join(SCRATCH, "zc-token")
ADMIN_TOKEN_FILE = os.path.expanduser("~/.zeroclaw/data/gateway-admin.token")
SECRETS = set()  # 実行中に知った秘密の文字列


def redact(s: str) -> str:
    for sec in sorted(SECRETS, key=len, reverse=True):
        if sec:
            s = s.replace(sec, "<REDACTED>")
    s = re.sub(r"Bearer [A-Za-z0-9._~+/=-]{8,}", "Bearer <REDACTED>", s)
    s = re.sub(r"sk-[A-Za-z0-9_-]{8,}", "<REDACTED>", s)
    s = re.sub(r"enc2:[0-9a-fA-F]+", "<REDACTED>", s)
    s = re.sub(r'("(?:token|pairing_code|paired_token|api_key|secret)"\s*:\s*")[^"]+(")', r"\1<REDACTED>\2", s)
    return s


def load_token():
    if os.path.exists(TOKEN_FILE):
        t = open(TOKEN_FILE).read().strip()
        SECRETS.add(t)
        return t
    return None


def http(method, path, body=None, headers=None, token=None, timeout=30):
    h = {"Accept": "application/json"}
    if body is not None:
        h["Content-Type"] = "application/json"
    if token:
        h["Authorization"] = f"Bearer {token}"
    h.update(headers or {})
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method, headers=h)
    t0 = time.time()
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            status, rh, raw = r.status, dict(r.headers), r.read()
    except urllib.error.HTTPError as e:
        status, rh, raw = e.code, dict(e.headers), e.read()
    ms = int((time.time() - t0) * 1000)
    text = raw.decode("utf-8", "replace")
    try:
        parsed = json.loads(text)
    except Exception:
        parsed = None
    return {"status": status, "headers": rh, "ms": ms, "text": text, "json": parsed, "req_headers": h, "req_body": body}


def _mask_text(v):
    return f"<本文は伏せた: {len(v)}文字>" if isinstance(v, str) else v


def shape_mask(name, body):
    """個人的な内容（メモリー・会話の本文）と巨大な本文を、形が分かる最小限に縮める。"""
    if isinstance(body, dict):
        if "entries" in body and "memory" in name:
            for e in body["entries"]:
                if isinstance(e, dict) and "content" in e:
                    e["content"] = _mask_text(e["content"])
        if "messages" in body and isinstance(body["messages"], list):
            for m in body["messages"]:
                if isinstance(m, dict) and m.get("content") is not None and "keep_content" not in name:
                    m["content"] = _mask_text(m["content"])
        if "release_notes" in body:
            body["release_notes"] = _mask_text(body["release_notes"])
        if name.endswith("openapi") and "paths" in body:
            paths = {}
            for pth, ops in body["paths"].items():
                paths[pth] = {}
                for meth, op in ops.items():
                    if isinstance(op, dict):
                        paths[pth][meth] = {"summary": op.get("summary"), "operationId": op.get("operationId"),
                                            "security": op.get("security"), "tags": op.get("tags"),
                                            "responses": sorted(op.get("responses", {}).keys()),
                                            "requestBody": bool(op.get("requestBody"))}
            body = {"info": body.get("info"), "paths": paths, "note": "巨大なため paths を要約（本物は GET /api/openapi.json）"}
    return body


def save_rest(name, method, path, res, note=None, body_limit=20000, mask_body=False):
    keep = {k: v for k, v in res["headers"].items() if k.lower() in ("content-type", "content-length", "retry-after")}
    rh = {k: ("Bearer <REDACTED>" if k.lower() == "authorization" else v) for k, v in res["req_headers"].items()}
    for k in list(rh):
        if k.lower() in ("x-pairing-code", "x-zeroclaw-admin-token", "x-gateway-admin-token"):
            rh[k] = "<REDACTED>"
    body = res["json"] if res["json"] is not None else res["text"][:body_limit]
    body = shape_mask(name, body)
    out = {
        "request": {"method": method, "path": path, "headers": rh, "body": res["req_body"]},
        "response": {"status": res["status"], "headers": keep, "elapsed_ms": res["ms"], "body": "<本文は伏せた>" if mask_body else body},
    }
    if note:
        out["note"] = note
    s = redact(json.dumps(out, ensure_ascii=False, indent=2))
    os.makedirs(REC, exist_ok=True)
    with open(os.path.join(REC, name + ".json"), "w") as f:
        f.write(s + "\n")
    print(f"{res['status']:>3} {method:6} {path}  -> {name}.json ({res['ms']} ms)")
    return res


def admin_header_name():
    return "X-ZeroClaw-Admin-Token"


# ---------------------------------------------------------------- pair
def cmd_pair():
    admin = open(ADMIN_TOKEN_FILE).read().strip()
    SECRETS.add(admin)
    # 認証なしの状態確認
    save_rest("rest_00_health_noauth", "GET", "/health", http("GET", "/health"))
    save_rest("rest_01_status_noauth_401", "GET", "/api/status", http("GET", "/api/status"))
    save_rest("rest_02_pair_wrong_code_403", "POST", "/pair", http("POST", "/pair", headers={"X-Pairing-Code": "000000"}),
              note="誤ったコードでの /pair（試行回数の制限に数える）")
    r = http("POST", "/admin/paircode/new", headers={"X-ZeroClaw-Admin-Token": admin})
    if r["status"] == 403 and r["json"]:
        # ヘッダー名がソースと違う場合に備え、正しい名前を表示（値は出さない）
        print("admin header rejected:", r["json"])
    code = (r["json"] or {}).get("pairing_code")
    if code:
        SECRETS.add(code)
    save_rest("rest_03_admin_paircode_new", "POST", "/admin/paircode/new", r,
              note="localhost 限定。data/gateway-admin.token の値をヘッダーで示す。コードは伏せた")
    if not code:
        sys.exit("コードが得られない")
    r = http("POST", "/pair", headers={"X-Pairing-Code": code})
    tok = (r["json"] or {}).get("token")
    if tok:
        SECRETS.add(tok)
        fd = os.open(TOKEN_FILE, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            f.write(tok)
    save_rest("rest_04_pair_ok", "POST", "/pair", r, note="トークンは伏せた。以後は Authorization: Bearer <token>")
    load_token()


# ---------------------------------------------------------------- rest
def cmd_rest():
    tok = load_token()
    items = [
        ("rest_10_health", "/health", False),
        ("rest_11_api_health", "/api/health", True),
        ("rest_12_status", "/api/status", True),
        ("rest_13_status_agent_main", "/api/status?agent=main", True),
        ("rest_14_agents_available", "/api/agents/available", True),
        ("rest_15_version_check", "/api/version/check", True),
        ("rest_16_sessions", "/api/sessions", True),
        ("rest_17_sessions_running", "/api/sessions/running", True),
        ("rest_20_tools", "/api/tools", True),
        ("rest_21_cron", "/api/cron", True),
        ("rest_22_cron_settings", "/api/cron/settings", True),
        ("rest_23_memory", "/api/memory", True),
        ("rest_24_cost", "/api/cost", True),
        ("rest_25_devices", "/api/devices", True),
        ("rest_26_agent_skills", "/api/agents/main/skills", True),
        ("rest_27_skill_bundles", "/api/skills/bundles", True),
        ("rest_28_integrations", "/api/integrations", True),
        ("rest_29_cli_tools", "/api/cli-tools", True),
        ("rest_30_channels", "/api/channels", True),
        ("rest_31_plugins", "/api/plugins", True),
        ("rest_32_events_history", "/api/events/history", True),
        ("rest_33_config_status", "/api/config/status", True),
        ("rest_34_config_sections", "/api/config/sections", True),
        ("rest_35_agent_workspace_list", "/api/agents/main/workspace/list", True),
        ("rest_36_personality", "/api/personality", True),
        ("rest_37_sops", "/api/sops", True),
        ("rest_38_canvas", "/api/canvas", True),
        ("rest_39_logs", "/api/logs?limit=5", True),
        ("rest_40_openapi", "/api/openapi.json", True),
    ]
    only = sys.argv[2:]
    for name, path, auth in items:
        if only and not any(o in name for o in only):
            continue
        r = http("GET", path, token=tok if auth else None)
        big = name.endswith("openapi")
        save_rest(name, "GET", path, r, body_limit=200000 if big else 20000,
                  mask_body=name in ("rest_23_memory", "rest_35_agent_workspace_list") and False)


# ---------------------------------------------------------------- websocket (最小の RFC 6455 クライアント)
class WS:
    def __init__(self, path, token, subprotocols=("zeroclaw.v1",)):
        self.sock = socket.create_connection((HOST, PORT), timeout=60)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (f"GET {path} HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
               f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
               f"Sec-WebSocket-Protocol: {', '.join(subprotocols)}\r\nAuthorization: Bearer {token}\r\n\r\n")
        self.sock.sendall(req.encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = self.sock.recv(4096)
            if not chunk:
                break
            buf += chunk
        head, _, rest = buf.partition(b"\r\n\r\n")
        self.handshake = head.decode("latin1")
        self.buf = rest
        self.ok = " 101 " in self.handshake.split("\r\n")[0]

    def send_text(self, text):
        payload = text.encode()
        hdr = bytearray([0x81])
        n = len(payload)
        if n < 126:
            hdr.append(0x80 | n)
        elif n < 65536:
            hdr.append(0x80 | 126); hdr += struct.pack(">H", n)
        else:
            hdr.append(0x80 | 127); hdr += struct.pack(">Q", n)
        mask = os.urandom(4)
        hdr += mask
        self.sock.sendall(bytes(hdr) + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def _read(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError("closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def recv(self, timeout=None):
        """(opcode, payload) を返す。ping には pong で答える。"""
        if timeout is not None:
            self.sock.settimeout(timeout)
        while True:
            b1, b2 = self._read(2)
            op = b1 & 0x0F
            n = b2 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._read(8))[0]
            payload = self._read(n)
            if op == 0x9:  # ping
                self.sock.sendall(bytes([0x8A, 0x80 | len(payload)]) + b"\0\0\0\0" + payload)  # マスク鍵0の pong
                yield_op = (0x9, payload)
                return yield_op
            return op, payload

    def close(self):
        try:
            self.sock.sendall(bytes([0x88, 0x80]) + b"\0\0\0\0")
        except Exception:
            pass
        self.sock.close()


class Recorder:
    def __init__(self, name, meta):
        os.makedirs(REC, exist_ok=True)
        self.f = open(os.path.join(REC, name + ".jsonl"), "w")
        self.t0 = time.time()
        self.write("meta", meta)

    def write(self, direction, obj, raw=None):
        rec = {"t": round(time.time() - self.t0, 3), "dir": direction}
        if isinstance(obj, (dict, list)):
            rec["frame"] = obj
        else:
            rec["raw"] = obj
        self.f.write(redact(json.dumps(rec, ensure_ascii=False)) + "\n")
        self.f.flush()


def run_ws(name, prompts, query, abort_after=None, idle_after_done=8.0, max_secs=240):
    tok = load_token()
    path = "/ws/chat?" + query
    ws = WS(path, tok)
    rec = Recorder(name, {"path": redact(path), "handshake": redact(ws.handshake), "subprotocol": "zeroclaw.v1",
                          "note": "t は接続からの秒。dir: send=クライアント→gateway, recv=gateway→クライアント"})
    print("handshake ok:", ws.ok)
    if not ws.ok:
        return
    session_id = None
    # 先頭: connect フレーム（省略可能）
    connect = {"type": "connect", "device_name": "teraclaw-probe", "capabilities": []}
    ws.send_text(json.dumps(connect)); rec.write("send", connect)
    pending = list(prompts)
    in_turn = False
    done_at = None
    aborted_sent = False
    start = time.time()
    first_chunk_at = None

    def pump(timeout):
        nonlocal session_id
        op, payload = ws.recv(timeout)
        if op == 0x1:
            try:
                fr = json.loads(payload.decode())
            except Exception:
                rec.write("recv", payload.decode("utf-8", "replace")); return None
            rec.write("recv", fr)
            if fr.get("type") == "session_start":
                session_id = fr.get("session_id")
            return fr
        rec.write("recv_ctrl", {"opcode": op, "len": len(payload)})
        return {"type": f"_ctrl{op}"}

    try:
        while time.time() - start < max_secs:
            try:
                fr = pump(2.0 if not in_turn else 15.0)
            except socket.timeout:
                fr = None
            except EOFError:
                rec.write("note", "接続が閉じた"); break
            t = fr.get("type") if fr else None
            if t == "connected" and pending and not in_turn:
                msg = {"type": "message", "content": pending.pop(0)}
                ws.send_text(json.dumps(msg, ensure_ascii=False)); rec.write("send", msg); in_turn = True
            elif t == "approval_request":
                dec = os.environ.get("ZC_APPROVE")
                if dec:
                    resp = {"type": "approval_response", "request_id": fr["request_id"], "decision": dec}
                    ws.send_text(json.dumps(resp)); rec.write("send", resp)
                elif abort_after is not None and not aborted_sent:
                    time.sleep(abort_after)
                    r = http("POST", f"/api/sessions/{session_id}/abort", token=tok)
                    rec.write("note", {"abort_http": r["json"], "status": r["status"]})
                    save_rest(name + "_abort_http", "POST", f"/api/sessions/{session_id}/abort", r)
                    aborted_sent = True
            elif t == "chunk" or t == "tool_call":
                if first_chunk_at is None:
                    first_chunk_at = time.time()
                if abort_after is not None and not aborted_sent and time.time() - first_chunk_at >= abort_after:
                    r = http("POST", f"/api/sessions/{session_id}/abort", token=tok)
                    rec.write("note", {"abort_http": r["json"], "status": r["status"]})
                    save_rest(name + "_abort_http", "POST", f"/api/sessions/{session_id}/abort", r)
                    aborted_sent = True
            elif t in ("done", "aborted") or (t == "error" and in_turn):
                in_turn = False; done_at = time.time()
                if pending:
                    msg = {"type": "message", "content": pending.pop(0)}
                    ws.send_text(json.dumps(msg, ensure_ascii=False)); rec.write("send", msg); in_turn = True; done_at = None
            if done_at and time.time() - done_at > idle_after_done:
                break
    finally:
        rec.write("note", f"終了。session_id={session_id}")
        ws.close()
    print("session_id:", session_id)
    return session_id


def cmd_after(sids):
    """依頼の後の状態を記録する。sids = [二往復の会話, 承認の会話, 中断した会話, cwd の会話]"""
    tok = load_token()
    two, appr, abort, cwd = sids
    items = [
        ("rest_50_sessions_after", "/api/sessions"),
        ("rest_51_session_messages_two_turns", f"/api/sessions/{two}/messages"),
        ("rest_52_session_state_idle", f"/api/sessions/{two}/state"),
        ("rest_53_session_messages_aborted", f"/api/sessions/{abort}/messages"),
        ("rest_54_session_state_aborted", f"/api/sessions/{abort}/state"),
        ("rest_55_session_messages_cwd", f"/api/sessions/{cwd}/messages"),
        ("rest_56_cost_after", "/api/cost"),
        ("rest_57_memory_after", "/api/memory"),
        ("rest_58_agent_skills_after", "/api/agents/main/skills"),
        ("rest_59_workspace_skills_dir", "/api/agents/main/workspace/list?path=skills"),
        ("rest_60_personality_main", "/api/personality?agent=main"),
        ("rest_61_session_state_unknown_404", "/api/sessions/does-not-exist/state"),
        ("rest_62_status_after", "/api/status?agent=main"),
        ("rest_63_cron_runs_unknown", "/api/cron/none/runs"),
    ]
    for name, path in items:
        save_rest(name, "GET", path, http("GET", path, token=tok))


def cmd_sse(name, secs):
    """GET /api/events（Server-Sent Events）を secs 秒だけ記録する。"""
    tok = load_token()
    rec = Recorder(name, {"path": "/api/events", "note": "SSE。行ごとに記録（data: 行は JSON）"})
    req = urllib.request.Request(BASE + "/api/events", headers={"Authorization": f"Bearer {tok}", "Accept": "text/event-stream"})
    t0 = time.time()
    with urllib.request.urlopen(req, timeout=secs + 5) as r:
        rec.write("meta", {"status": r.status, "content-type": r.headers.get("content-type")})
        r.fp.raw._sock.settimeout(2) if hasattr(r.fp, "raw") and hasattr(r.fp.raw, "_sock") else None
        while time.time() - t0 < secs:
            try:
                line = r.readline()
            except Exception:
                continue
            if not line:
                break
            line = line.decode("utf-8", "replace").rstrip("\n")
            if not line:
                continue
            if line.startswith("data:"):
                try:
                    rec.write("recv", json.loads(line[5:].strip()))
                except Exception:
                    rec.write("recv", line)
            else:
                rec.write("recv_line", line)


def cmd_handshakes():
    """認証・パラメーターの違いによる /ws/chat のアップグレードの結果を記録する（依頼は送らない）。"""
    tok = load_token()
    out = []

    def attempt(label, path, hdr_auth=True, subproto=None, extra_connect=None):
        sock = socket.create_connection((HOST, PORT), timeout=10)
        key = base64.b64encode(os.urandom(16)).decode()
        h = f"GET {path} HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
        if subproto:
            h += f"Sec-WebSocket-Protocol: {subproto}\r\n"
        if hdr_auth:
            h += f"Authorization: Bearer {tok}\r\n"
        sock.sendall((h + "\r\n").encode())
        buf = b""
        sock.settimeout(3)
        try:
            while b"\r\n\r\n" not in buf:
                c = sock.recv(4096)
                if not c:
                    break
                buf += c
        except socket.timeout:
            pass
        head, _, rest = buf.partition(b"\r\n\r\n")
        frames = []
        first = head.decode("latin1").split("\r\n")[0]
        body = rest
        if " 101 " in first:
            w = WS.__new__(WS); w.sock = sock; w.buf = rest
            if extra_connect is not None:
                w.send_text(json.dumps(extra_connect))
            try:
                while True:
                    op, pl = w.recv(3)
                    frames.append({"op": op, "payload": pl.decode("utf-8", "replace")[:300]})
                    if len(frames) >= 4:
                        break
            except Exception as e:
                frames.append({"end": type(e).__name__})
            w.close()
        else:
            try:
                body = rest + sock.recv(4096)
            except Exception:
                pass
            sock.close()
        out.append({"label": label, "path": redact(path), "status_line": first, "body": redact(body.decode("utf-8", "replace"))[:300], "frames": frames})
        print(label, "->", first)

    attempt("no_token", "/ws/chat?agent=main", hdr_auth=False)
    attempt("query_token", f"/ws/chat?agent=main&token={tok}", hdr_auth=False)
    attempt("subprotocol_bearer", "/ws/chat?agent=main", hdr_auth=False, subproto=f"zeroclaw.v1, bearer.{tok}")
    attempt("missing_agent", "/ws/chat")
    attempt("unknown_agent", "/ws/chat?agent=nope")
    attempt("invalid_cwd", "/ws/chat?agent=main", extra_connect={"type": "connect", "cwd": "/nonexistent/dir"})
    attempt("valid_cwd_connect_frame", "/ws/chat?agent=main", extra_connect={"type": "connect", "cwd": os.path.expanduser("~/Github/teraclaw")})
    attempt("bad_first_frame_type", "/ws/chat?agent=main", extra_connect={"type": "ping"})
    with open(os.path.join(REC, "ws_05_handshakes.json"), "w") as f:
        f.write(redact(json.dumps(out, ensure_ascii=False, indent=2)) + "\n")


if __name__ == "__main__":
    c = sys.argv[1] if len(sys.argv) > 1 else ""
    if c == "pair":
        cmd_pair()
    elif c == "rest":
        cmd_rest()
    elif c == "ws":
        name, prompt = sys.argv[2], sys.argv[3:]
        sid = os.environ.get("ZC_SESSION", "")
        q = "agent=main" + (f"&session_id={sid}" if sid else "") + (f"&cwd={os.environ['ZC_CWD']}" if os.environ.get("ZC_CWD") else "") + (f"&name={os.environ['ZC_NAME']}" if os.environ.get("ZC_NAME") else "")
        run_ws(name, prompt, q, idle_after_done=float(os.environ.get("ZC_IDLE", "8")))
    elif c == "rest-after":
        cmd_after(sys.argv[2:])
    elif c == "sse":
        cmd_sse(sys.argv[2], float(sys.argv[3]))
    elif c == "ws-handshakes":
        cmd_handshakes()
    elif c == "ws-resume":
        # 依頼は送らず、既存の session_id で再接続して session_start だけ記録する
        name, sid = sys.argv[2], sys.argv[3]
        run_ws(name, [], f"agent=main&session_id={sid}", idle_after_done=2, max_secs=4)
    elif c == "ws-abort":
        name, prompt = sys.argv[2], sys.argv[3:]
        run_ws(name, prompt, "agent=main&name=probe-abort", abort_after=float(os.environ.get("ZC_ABORT_AFTER", "1.5")), idle_after_done=5)
    else:
        print(__doc__)
