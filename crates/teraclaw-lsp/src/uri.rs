//! ファイルのパス ⇄ `file:` の URI（RFC 8089）。
//!
//! - パスの各バイトのうち、英数字と `-._~/` 以外を `%XX` にする（空白・日本語・`#`・`%`・`?` を含むパス）
//! - 読むときは `file://`（`file://localhost/` も）を外し、`%XX` を戻す。`file:` 以外・壊れた `%` は `None`
//! - Windows のドライブ（`file:///C:/...`）は Windows でだけ解く（このクレートは macOS で試験している）

use std::path::{Path, PathBuf};

/// 絶対パス → `file:` の URI の文字列。
pub fn path_to_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    let s = {
        let t = s.replace('\\', "/");
        if t.starts_with('/') {
            t
        } else {
            format!("/{t}")
        }
    };
    let mut out = String::from("file://");
    for b in s.as_bytes() {
        let c = *b;
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// `file:` の URI → パス。
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let h = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    #[cfg(windows)]
    let s = {
        let t = s.strip_prefix('/').unwrap_or(&s);
        t.replace('/', "\\")
    };
    Some(PathBuf::from(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn round_trip_with_spaces_japanese_and_reserved_characters() {
        for p in [
            "/tmp/a b/メモ.py",
            "/tmp/x#y%z?w.rs",
            "/Users/someone/プロジェクト/src/main.rs",
            "/tmp/plain-file_1.~ts",
        ] {
            let uri = path_to_uri(Path::new(p));
            assert!(uri.starts_with("file:///"), "{uri}");
            assert!(
                !uri.contains(' ') && !uri.contains('#') && !uri.contains('?'),
                "{uri}"
            );
            assert_eq!(uri_to_path(&uri), Some(PathBuf::from(p)), "{uri}");
        }
        assert_eq!(path_to_uri(Path::new("/a b")), "file:///a%20b");
    }

    #[cfg(unix)]
    #[test]
    fn reads_server_spellings_and_rejects_others() {
        assert_eq!(
            uri_to_path("file:///tmp/a%20b"),
            Some(PathBuf::from("/tmp/a b"))
        );
        assert_eq!(
            uri_to_path("file://localhost/tmp/a"),
            Some(PathBuf::from("/tmp/a"))
        );
        // 小文字の %xx も受ける
        assert_eq!(
            uri_to_path("file:///tmp/%e3%83%a1"),
            Some(PathBuf::from("/tmp/メ"))
        );
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
        assert_eq!(uri_to_path("https://example.com/a"), None);
        assert_eq!(uri_to_path("file:///tmp/%zz"), None);
        assert_eq!(uri_to_path("file:///tmp/%e3"), None); // UTF-8 として壊れている
    }
}
