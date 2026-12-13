//! LSP の基本の枠組み（Base Protocol）: `Content-Length: N\r\n\r\n` の見出しと、N バイトの JSON の本文。
//!
//! 仕様: <https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#baseProtocol>
//!
//! - 見出しの名前は大文字・小文字を区別しない（HTTP と同じ）。`Content-Type` は読み飛ばす
//! - 本文の長さは**バイト数**（文字数ではない）。上限（[`MAX_BODY`]）を超えるものは読まずに誤りにする
//!   （外部のプロセスの出力は信用しない。principles.md §3）

use std::io::{self, BufRead, Write};

use serde_json::Value;

/// 1 つの本文の上限（64 MiB）。これを超える見出しは壊れた・悪意のある出力とみなす。
pub const MAX_BODY: usize = 64 * 1024 * 1024;
/// 見出しの 1 行の上限。
const MAX_HEADER_LINE: usize = 8 * 1024;

/// 読み取りの誤り。
#[derive(Debug)]
pub enum FrameError {
    /// 相手が出力を閉じた（見出しの途中でなければ正常の終わり）。
    Eof,
    Io(io::Error),
    /// 見出し・本文が仕様に合わない。
    Invalid(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Eof => write!(f, "end of stream"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Invalid(m) => write!(f, "invalid message: {m}"),
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 1 つのメッセージを読む（届くまで待つ）。
pub fn read_message(r: &mut impl BufRead) -> Result<Value, FrameError> {
    let mut length: Option<usize> = None;
    let mut line = Vec::new();
    let mut first = true;
    loop {
        line.clear();
        let n = read_line_limited(r, &mut line)?;
        if n == 0 {
            return Err(if first {
                FrameError::Eof
            } else {
                FrameError::Invalid("stream ended inside the header".into())
            });
        }
        first = false;
        // 行末の \r\n（\n だけも受ける）を除く
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        if line.is_empty() {
            break;
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| FrameError::Invalid("header is not ASCII".into()))?;
        let Some((name, value)) = text.split_once(':') else {
            return Err(FrameError::Invalid(format!("bad header line: {text:?}")));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let v: usize = value
                .trim()
                .parse()
                .map_err(|_| FrameError::Invalid(format!("bad Content-Length: {value:?}")))?;
            if v > MAX_BODY {
                return Err(FrameError::Invalid(format!(
                    "message of {v} bytes exceeds the limit of {MAX_BODY} bytes"
                )));
            }
            length = Some(v);
        }
        // Content-Type 等は読み飛ばす（本文は UTF-8 の JSON とみなす）
    }
    let Some(len) = length else {
        return Err(FrameError::Invalid("missing Content-Length".into()));
    };
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            FrameError::Invalid("stream ended inside the body".into())
        } else {
            FrameError::Io(e)
        }
    })?;
    serde_json::from_slice(&body).map_err(|e| FrameError::Invalid(format!("body is not JSON: {e}")))
}

/// 見出しの 1 行を上限つきで読む（改行の無い巨大な出力でメモリを使い切らない）。
fn read_line_limited(r: &mut impl BufRead, out: &mut Vec<u8>) -> Result<usize, FrameError> {
    let mut total = 0;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Ok(total);
        }
        let (take, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        out.extend_from_slice(&buf[..take]);
        r.consume(take);
        total += take;
        if total > MAX_HEADER_LINE {
            return Err(FrameError::Invalid("header line too long".into()));
        }
        if done {
            return Ok(total);
        }
    }
}

/// 1 つのメッセージを書く（呼び出し側で flush 済みになる）。
pub fn write_message(w: &mut impl Write, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(msg)?;
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    fn frame(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn round_trip_with_multibyte_body() {
        let msg = json!({"jsonrpc": "2.0", "method": "x", "params": {"text": "日本語😀"}});
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).unwrap();
        // 長さはバイト数
        let head = String::from_utf8_lossy(&buf[..30]).to_string();
        let body_len = serde_json::to_vec(&msg).unwrap().len();
        assert!(head.starts_with(&format!("Content-Length: {body_len}\r\n\r\n")));
        let back = read_message(&mut Cursor::new(buf)).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn reads_two_messages_and_ignores_case_and_content_type() {
        let mut data = b"content-length: 7\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{\"a\":1}".to_vec();
        data.extend(frame("{\"b\":2}"));
        let mut c = Cursor::new(data);
        assert_eq!(read_message(&mut c).unwrap(), json!({"a": 1}));
        assert_eq!(read_message(&mut c).unwrap(), json!({"b": 2}));
        assert!(matches!(read_message(&mut c), Err(FrameError::Eof)));
    }

    #[test]
    fn rejects_bad_frames() {
        let bad = |s: &[u8]| read_message(&mut Cursor::new(s.to_vec()));
        assert!(matches!(bad(b"\r\n{}"), Err(FrameError::Invalid(_))));
        assert!(matches!(
            bad(b"Content-Length: x\r\n\r\n"),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            bad(b"Content-Length: 10\r\n\r\n{}"),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            bad(b"Content-Length: 2\r\n"),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            bad(b"Content-Length: 3\r\n\r\nabc"),
            Err(FrameError::Invalid(_))
        ));
        let huge = format!("Content-Length: {}\r\n\r\n", MAX_BODY + 1);
        assert!(matches!(bad(huge.as_bytes()), Err(FrameError::Invalid(_))));
        let long_line = vec![b'a'; MAX_HEADER_LINE + 10];
        assert!(matches!(bad(&long_line), Err(FrameError::Invalid(_))));
    }
}
