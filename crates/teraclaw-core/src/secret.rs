//! 秘密の文字列（ベアラートークンなど）。Debug・Display で中身を出さない。
//! 設定への保存を避けるため Serialize は実装しない。OS の保管庫への書き込みは明示的に行う。

use std::fmt;

/// 秘密の文字列。中身は [`SecretString::expose`] でだけ取り出す。
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// 中身を取り出す（ヘッダーに載せる直前だけ使う。ログ・エラー文に渡さない）。
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

#[cfg(test)]
mod tests {
    use super::SecretString;

    #[test]
    fn never_prints_the_value() {
        let s = SecretString::new("zc_supersecret");
        assert!(!format!("{s:?}").contains("supersecret"));
        assert!(!format!("{s}").contains("supersecret"));
        assert!(!format!("{:?}", Some(&s)).contains("supersecret"));
        assert_eq!(s.expose(), "zc_supersecret");
    }
}
