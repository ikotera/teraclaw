//! 時刻（RFC 3339 の読み書き）。依存を増やさないため、必要な分だけを自前で持つ。
//!
//! gateway は `2026-12-08T11:06:02.415228+00:00` の形で時刻を返す。並べ替えに使うので、
//! UTC の Unix 時刻（マイクロ秒）に直して比較する。

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// UTC の時刻（Unix 時刻のマイクロ秒）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    unix_micros: i64,
}

impl Timestamp {
    /// Unix 時刻のマイクロ秒から作る。
    pub const fn from_unix_micros(unix_micros: i64) -> Self {
        Self { unix_micros }
    }

    /// Unix 時刻のマイクロ秒。
    pub const fn unix_micros(self) -> i64 {
        self.unix_micros
    }

    /// RFC 3339（`YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`）を読む。読めなければ `None`。
    /// 区切りの `T` は小文字・空白も受け付ける。小数部は 7 桁目以降を切り捨てる。
    pub fn parse_rfc3339(s: &str) -> Option<Self> {
        let b = s.trim().as_bytes();
        if b.len() < 20 {
            return None;
        }
        let year = digits(b, 0, 4)?;
        expect(b, 4, b'-')?;
        let month = digits(b, 5, 2)?;
        expect(b, 7, b'-')?;
        let day = digits(b, 8, 2)?;
        if !matches!(b.get(10), Some(b'T' | b't' | b' ')) {
            return None;
        }
        let hour = digits(b, 11, 2)?;
        expect(b, 13, b':')?;
        let minute = digits(b, 14, 2)?;
        expect(b, 16, b':')?;
        let second = digits(b, 17, 2)?;
        if !(1..=12).contains(&month)
            || day < 1
            || day > days_in_month(year, month)
            || hour > 23
            || minute > 59
            || second > 60
        {
            return None;
        }
        let mut i = 19;
        let mut micros: i64 = 0;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while let Some(c) = b.get(i).filter(|c| c.is_ascii_digit()) {
                let n = i - start;
                if n < 6 {
                    micros = micros * 10 + i64::from(c - b'0');
                }
                i += 1;
            }
            let n = i - start;
            if n == 0 {
                return None;
            }
            for _ in n..6 {
                micros *= 10;
            }
        }
        let offset_secs: i64 = match b.get(i) {
            Some(b'Z' | b'z') => {
                i += 1;
                0
            }
            Some(sign @ (b'+' | b'-')) => {
                let oh = digits(b, i + 1, 2)?;
                expect(b, i + 3, b':')?;
                let om = digits(b, i + 4, 2)?;
                if oh > 23 || om > 59 {
                    return None;
                }
                let secs = oh * 3600 + om * 60;
                let sign = *sign;
                i += 6;
                if sign == b'-' { -secs } else { secs }
            }
            _ => return None,
        };
        if i != b.len() {
            return None;
        }
        let days = days_from_civil(year, month, day);
        let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs;
        Some(Self {
            unix_micros: secs.checked_mul(1_000_000)?.checked_add(micros)?,
        })
    }

    /// UTC の RFC 3339（マイクロ秒、末尾 `Z`）。
    pub fn to_rfc3339(self) -> String {
        let (date, secs_of_day, micros) = self.split();
        let (y, m, d) = date;
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{micros:06}Z",
            secs_of_day / 3600,
            (secs_of_day / 60) % 60,
            secs_of_day % 60
        )
    }

    /// 一覧の表示用の短い形（UTC、分まで）: `2026-12-08 11:06`。
    pub fn format_short_utc(self) -> String {
        let ((y, m, d), secs_of_day, _) = self.split();
        format!(
            "{y:04}-{m:02}-{d:02} {:02}:{:02}",
            secs_of_day / 3600,
            (secs_of_day / 60) % 60
        )
    }

    /// 今の時刻（OS の時計）。
    pub fn now() -> Self {
        let micros = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        Self::from_unix_micros(micros)
    }

    /// `now` から見た経過の短い表示（一覧の「最後の更新」）。経過時間だけで決めるので
    /// タイムゾーンに依存しない（「昨日」は 24〜48 時間前の意味）。
    ///
    /// たった今（1 分未満・未来）／N 分前／N 時間前／昨日／N 日前（30 日未満）／
    /// N か月前（1 年未満、30 日を 1 か月とみなす）／N 年前（365 日を 1 年とみなす）。
    pub fn relative(self, now: Timestamp) -> String {
        let secs = now.unix_micros.saturating_sub(self.unix_micros) / 1_000_000;
        const MIN: i64 = 60;
        const HOUR: i64 = 60 * MIN;
        const DAY: i64 = 24 * HOUR;
        match secs {
            s if s < MIN => "just now".into(),
            s if s < HOUR => format!("{}m ago", s / MIN),
            s if s < DAY => format!("{}h ago", s / HOUR),
            s if s < 2 * DAY => "yesterday".into(),
            s if s < 30 * DAY => format!("{}d ago", s / DAY),
            s if s < 365 * DAY => format!("{}mo ago", s / (30 * DAY)),
            s => format!("{}y ago", s / (365 * DAY)),
        }
    }

    /// 経過の表示が次に変わるまでの秒数の目安（画面の描き直しの間隔に使う）。
    pub fn relative_refresh_secs(self, now: Timestamp) -> u64 {
        let secs = now.unix_micros.saturating_sub(self.unix_micros) / 1_000_000;
        if secs < 3600 { 60 } else { 3600 }
    }

    fn split(self) -> ((i64, i64, i64), i64, i64) {
        let secs = self.unix_micros.div_euclid(1_000_000);
        let micros = self.unix_micros.rem_euclid(1_000_000);
        let days = secs.div_euclid(86_400);
        let secs_of_day = secs.rem_euclid(86_400);
        (civil_from_days(days), secs_of_day, micros)
    }
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Timestamp({})", self.to_rfc3339())
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_rfc3339())
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_rfc3339())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse_rfc3339(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("not an RFC 3339 timestamp: {s}")))
    }
}

fn digits(b: &[u8], start: usize, len: usize) -> Option<i64> {
    let slice = b.get(start..start + len)?;
    let mut v: i64 = 0;
    for c in slice {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + i64::from(c - b'0');
    }
    Some(v)
}

fn expect(b: &[u8], at: usize, c: u8) -> Option<()> {
    (b.get(at) == Some(&c)).then_some(())
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 1970-01-01 からの日数（Howard Hinnant の days_from_civil）。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::Timestamp;

    #[test]
    fn parses_gateway_format() {
        let t = Timestamp::parse_rfc3339("2026-12-08T11:06:02.415228+00:00");
        let t = t.map(Timestamp::to_rfc3339);
        assert_eq!(t.as_deref(), Some("2026-12-08T11:06:02.415228Z"));
    }

    #[test]
    fn offsets_are_normalized_to_utc() {
        let a = Timestamp::parse_rfc3339("2026-12-08T20:06:02+09:00");
        let b = Timestamp::parse_rfc3339("2026-12-08T11:06:02Z");
        assert!(a.is_some());
        assert_eq!(a, b);
    }

    #[test]
    fn epoch_and_leap_day() {
        assert_eq!(
            Timestamp::parse_rfc3339("1970-01-01T00:00:00Z").map(Timestamp::unix_micros),
            Some(0)
        );
        let leap = Timestamp::parse_rfc3339("2024-02-29T23:59:59.5Z");
        assert_eq!(
            leap.map(Timestamp::to_rfc3339).as_deref(),
            Some("2024-02-29T23:59:59.500000Z")
        );
        assert_eq!(
            leap.map(Timestamp::format_short_utc).as_deref(),
            Some("2024-02-29 23:59")
        );
    }

    #[test]
    fn rejects_garbage() {
        for s in [
            "",
            "yesterday",
            "2026-13-01T00:00:00Z",
            "2023-02-29T00:00:00Z",
            "2026-12-08T11:06:02",
            "2026-12-08T11:06:02.Z",
            "2026-12-08T11:06:02Zjunk",
        ] {
            assert_eq!(Timestamp::parse_rfc3339(s), None, "{s}");
        }
    }

    #[test]
    fn serde_round_trip() {
        let t = Timestamp::parse_rfc3339("2026-12-08T01:55:39.012351+00:00");
        let json = serde_json::to_string(&t).unwrap_or_default();
        assert_eq!(json, "\"2026-12-08T01:55:39.012351Z\"");
        let back: Option<Timestamp> = serde_json::from_str(&json).ok();
        assert_eq!(back, t);
    }

    #[test]
    fn relative_labels() {
        let now = Timestamp::from_unix_micros(1_800_000_000_000_000);
        let ago = |secs: i64| Timestamp::from_unix_micros(now.unix_micros() - secs * 1_000_000);
        let cases: [(i64, &str); 12] = [
            (-30, "just now"),
            (0, "just now"),
            (59, "just now"),
            (60, "1m ago"),
            (3_599, "59m ago"),
            (3_600, "1h ago"),
            (86_399, "23h ago"),
            (86_400, "yesterday"),
            (2 * 86_400, "2d ago"),
            (29 * 86_400, "29d ago"),
            (95 * 86_400, "3mo ago"),
            (800 * 86_400, "2y ago"),
        ];
        for (secs, want) in cases {
            assert_eq!(ago(secs).relative(now), want, "{secs} 秒前");
        }
        assert_eq!(ago(10).relative_refresh_secs(now), 60);
        assert_eq!(ago(7_200).relative_refresh_secs(now), 3600);
        assert!(Timestamp::now().unix_micros() > now.unix_micros() - 10_i64.pow(15));
    }
}
