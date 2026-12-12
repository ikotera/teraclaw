//! 出力が続くときの描き直しの間引き。
//!
//! 端末の出力の解析は PTY の読み取りのスレッドで行い、画面には「新しい内容がある」とだけ知らせる。
//! 知らせのたびに描き直すと、大量の出力（大きなファイルの `cat`）で UI のスレッドが描画だけに
//! 使われるので、前回の描画から `min_interval` が経つまでは次の描画を待たせる。

use std::time::{Duration, Instant};

/// 次にいつ描くか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// すぐ描いてよい。
    Now,
    /// この時間だけ待ってから描く。
    After(Duration),
}

/// 描き直しの間引き。
#[derive(Clone, Debug)]
pub struct Throttle {
    min_interval: Duration,
    last: Option<Instant>,
}

impl Throttle {
    /// `min_interval`（既定は 16 ms ≒ 60 fps の 1 フレーム）。
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last: None,
        }
    }

    /// 知らせが来たときに、次にいつ描くかを返す。
    pub fn on_wake(&self, now: Instant) -> Next {
        match self.last {
            Some(last) => {
                let since = now.saturating_duration_since(last);
                if since >= self.min_interval {
                    Next::Now
                } else {
                    Next::After(self.min_interval - since)
                }
            }
            None => Next::Now,
        }
    }

    /// 描いたことを記録する。
    pub fn drew(&mut self, now: Instant) {
        self.last = Some(now);
    }
}

impl Default for Throttle {
    fn default() -> Self {
        Self::new(Duration::from_millis(16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_wake_draws_now_then_waits() {
        let t0 = Instant::now();
        let mut th = Throttle::new(Duration::from_millis(16));
        assert_eq!(th.on_wake(t0), Next::Now);
        th.drew(t0);
        assert_eq!(
            th.on_wake(t0 + Duration::from_millis(4)),
            Next::After(Duration::from_millis(12))
        );
        assert_eq!(th.on_wake(t0 + Duration::from_millis(16)), Next::Now);
        assert_eq!(th.on_wake(t0 + Duration::from_millis(100)), Next::Now);
    }

    #[test]
    fn burst_of_wakes_is_bounded() {
        // 1 秒の間に 1 ms ごとに知らせが来ても、描くのは最大 63 回程度（16 ms 間隔）
        let t0 = Instant::now();
        let mut th = Throttle::default();
        let mut draws = 0;
        for ms in 0..1000u64 {
            let now = t0 + Duration::from_millis(ms);
            if th.on_wake(now) == Next::Now {
                th.drew(now);
                draws += 1;
            }
        }
        assert!(draws <= 63, "draws = {draws}");
        assert!(draws >= 60, "draws = {draws}");
    }
}
