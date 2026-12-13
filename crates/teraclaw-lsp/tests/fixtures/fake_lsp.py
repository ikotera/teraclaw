"""試験用の偽の言語サーバー（標準ライブラリだけ。ネットワーク・ファイルの書き込みは記録のファイルだけ）。

使い方: python3 -I fake_lsp.py <記録のファイル> [選択肢...]

選択肢:
  encoding=utf-8|utf-16   サーバーが選ぶ位置の単位（utf-8 はクライアントが申し出たときだけ）
  delay=秒                補完の応答を遅らせる
  init_delay=秒           initialize の応答を遅らせる
  crash_on_init           initialize を受けたら終わる（起動の失敗）
  ignore_shutdown         shutdown に答えない（止める処理の時間の上限の確認）
  name=名前               serverInfo.name
  count=ファイル           起動したら、そのファイルに 1 行（"start <pid>"）足す（起動の回数の確認）
  pull                    診断を取りに行く形（textDocument/diagnostic）にも答え、"WARN" の位置を返す。
                          初期化の後に workspace/diagnostic/refresh を送る

振る舞い:
  - 受けたメッセージの method（応答は "response:<id>"）を 1 行ずつ記録する
  - 初期化の後に workspace/configuration・workspace/applyEdit・client/registerCapability を求め、答えを記録する
  - 文書の本文に "ERR" があれば、その位置（選んだ単位）に診断を出す。"CRASH" があれば終わる（終了コード 3）
  - 補完: 求められた位置を "pos:<行>:<桁>" のラベルで返し、カーソルの前の単語を置き換える textEdit を付ける
"""

import json
import os
import sys
import time

log_path = sys.argv[1]
opts = {}
for a in sys.argv[2:]:
    k, _, v = a.partition("=")
    opts[k] = v

# 起動の回数（何かを受け取る前に記録する。起動しただけで数える）
if "count" in opts:
    with open(opts["count"], "a", encoding="utf-8") as f:
        f.write("start %d\n" % os.getpid())

docs = {}
encoding = "utf-16"
next_id = 1000
pending = {}


def log(line):
    with open(log_path, "a", encoding="utf-8") as f:
        f.write(line + "\n")


def read():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        k, _, v = line.decode().partition(":")
        headers[k.strip().lower()] = v.strip()
    n = int(headers["content-length"])
    body = sys.stdin.buffer.read(n)
    return json.loads(body.decode("utf-8"))


def send(msg):
    msg["jsonrpc"] = "2.0"
    body = json.dumps(msg, ensure_ascii=False).encode("utf-8")
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def units(s):
    if encoding == "utf-8":
        return len(s.encode("utf-8"))
    return len(s.encode("utf-16-le")) // 2


def publish(uri, version):
    text = docs[uri]
    diags = []
    for ln, line in enumerate(text.split("\n")):
        start = 0
        while True:
            i = line.find("ERR", start)
            if i < 0:
                break
            col = units(line[:i])
            diags.append({
                "range": {"start": {"line": ln, "character": col},
                          "end": {"line": ln, "character": col + 3}},
                "severity": 1,
                "source": "fake",
                "message": "fake error at ERR",
            })
            start = i + 3
    send({"method": "textDocument/publishDiagnostics",
          "params": {"uri": uri, "version": version, "diagnostics": diags}})
    if "CRASH" in text:
        log("crashing")
        sys.exit(3)


def pull_items(text):
    items = []
    for ln, line in enumerate(text.split("\n")):
        i = line.find("WARN")
        if i >= 0:
            col = units(line[:i])
            items.append({"range": {"start": {"line": ln, "character": col},
                                    "end": {"line": ln, "character": col + 4}},
                          "severity": 2, "source": "fake-pull", "message": "fake warning at WARN"})
    return items


def request(method, params):
    global next_id
    next_id += 1
    pending[next_id] = method
    send({"id": next_id, "method": method, "params": params})


def main():
    global encoding
    while True:
        msg = read()
        if msg is None:
            log("eof")
            return
        method = msg.get("method")
        if method is None:
            log("response:%s:%s" % (pending.pop(msg.get("id"), "?"),
                                    json.dumps(msg.get("result", msg.get("error")), ensure_ascii=False)))
            continue
        log(method)
        mid = msg.get("id")
        params = msg.get("params") or {}
        if method == "initialize":
            if "crash_on_init" in opts:
                sys.exit(2)
            if "init_delay" in opts:
                time.sleep(float(opts["init_delay"]))
            offered = params.get("capabilities", {}).get("general", {}).get("positionEncodings", [])
            want = opts.get("encoding", "utf-16")
            encoding = want if want in offered else "utf-16"
            log("processId:%s" % params.get("processId"))
            log("env:" + json.dumps({k: v for k, v in os.environ.items()
                                     if k.startswith("TERACLAW_") or k in ("PATH", "CARGO_NET_OFFLINE")},
                                    sort_keys=True))
            log("cwd:" + os.getcwd())
            log("initializationOptions:%s" % json.dumps(params.get("initializationOptions"), sort_keys=True))
            send({"id": mid, "result": {
                "capabilities": {
                    "positionEncoding": encoding,
                    "textDocumentSync": {"openClose": True, "change": 1, "save": {"includeText": False}},
                    "completionProvider": {"triggerCharacters": ["."]},
                    **({"diagnosticProvider": {"interFileDependencies": False, "workspaceDiagnostics": False}}
                       if "pull" in opts else {}),
                },
                "serverInfo": {"name": opts.get("name", "fake-lsp"), "version": "0.1"},
            }})
        elif method == "initialized":
            request("workspace/configuration", {"items": [{"section": "fake"}, {"section": "missing"}]})
            request("workspace/applyEdit", {"edit": {"changes": {}}})
            request("client/registerCapability", {"registrations": []})
            if "pull" in opts:
                request("workspace/diagnostic/refresh", None)
        elif method == "textDocument/didOpen":
            td = params["textDocument"]
            docs[td["uri"]] = td["text"]
            publish(td["uri"], td["version"])
        elif method == "textDocument/didChange":
            td = params["textDocument"]
            docs[td["uri"]] = params["contentChanges"][-1]["text"]
            publish(td["uri"], td["version"])
        elif method == "textDocument/didClose":
            docs.pop(params["textDocument"]["uri"], None)
        elif method == "textDocument/completion":
            if "delay" in opts:
                time.sleep(float(opts["delay"]))
            pos = params["position"]
            ctx = params.get("context", {})
            log("completion_at:%d:%d:%s" % (pos["line"], pos["character"], json.dumps(ctx, sort_keys=True)))
            line = docs[params["textDocument"]["uri"]].split("\n")[pos["line"]]
            # 位置（選んだ単位）→ 文字の位置
            prefix_units = 0
            idx = 0
            while idx < len(line) and prefix_units + units(line[idx]) <= pos["character"]:
                prefix_units += units(line[idx])
                idx += 1
            start = idx
            while start > 0 and (line[start - 1].isalnum() or line[start - 1] == "_"):
                start -= 1
            word_start_units = units(line[:start])
            send({"id": mid, "result": {"isIncomplete": False, "items": [
                {"label": "pos:%d:%d" % (pos["line"], pos["character"])},
                {"label": "replaced", "textEdit": {
                    "range": {"start": {"line": pos["line"], "character": word_start_units},
                              "end": {"line": pos["line"], "character": pos["character"]}},
                    "newText": "replaced"}},
            ]}})
        elif method == "textDocument/diagnostic":
            text = docs.get(params["textDocument"]["uri"], "")
            send({"id": mid, "result": {"kind": "full", "items": pull_items(text)}})
        elif method == "$/cancelRequest":
            pass
        elif method == "shutdown":
            if "ignore_shutdown" in opts:
                continue
            send({"id": mid, "result": None})
        elif method == "exit":
            log("exiting")
            return
        elif mid is not None:
            send({"id": mid, "error": {"code": -32601, "message": "unknown"}})


main()
