//! フレームの間隔の集計（平均・最大・16.7 ms と 25 ms を超えた割合）。

use std::time::Instant;

/// 60 fps の1フレームの時間（ミリ秒）。
pub const FRAME_BUDGET_MS: f64 = 1000.0 / 60.0;
/// 1フレームを落としたとみなす間隔（ミリ秒）。60 Hz の画面で 1.5 フレーム分。
pub const DROPPED_MS: f64 = 25.0;

#[derive(Default)]
pub struct FrameStats {
    last: Option<Instant>,
    intervals_ms: Vec<f64>,
}

impl FrameStats {
    /// フレームの到着を記録する（最初の1回は間隔を持たない）。
    pub fn tick(&mut self, now: Instant) {
        if let Some(last) = self.last {
            self.intervals_ms
                .push(now.duration_since(last).as_secs_f64() * 1000.0);
        }
        self.last = Some(now);
    }

    pub fn summary(&self) -> Option<Summary> {
        summarize(&self.intervals_ms)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub frames: usize,
    pub avg_ms: f64,
    pub max_ms: f64,
    pub p99_ms: f64,
    pub over_budget_pct: f64,
    pub dropped_pct: f64,
}

pub fn summarize(intervals_ms: &[f64]) -> Option<Summary> {
    if intervals_ms.is_empty() {
        return None;
    }
    let n = intervals_ms.len();
    let sum: f64 = intervals_ms.iter().sum();
    let max = intervals_ms.iter().copied().fold(0.0_f64, f64::max);
    let mut sorted = intervals_ms.to_vec();
    sorted.sort_by(f64::total_cmp);
    let p99_index = ((n as f64) * 0.99).ceil() as usize;
    let p99 = sorted
        .get(p99_index.saturating_sub(1).min(n - 1))
        .copied()
        .unwrap_or(max);
    // 画面の更新の揺らぎ（16.67 ms ± 0.数 ms）を超過に数えないよう、0.5 ms の余裕を見る
    let over = intervals_ms
        .iter()
        .filter(|&&ms| ms > FRAME_BUDGET_MS + 0.5)
        .count();
    let dropped = intervals_ms.iter().filter(|&&ms| ms > DROPPED_MS).count();
    Some(Summary {
        frames: n,
        avg_ms: sum / n as f64,
        max_ms: max,
        p99_ms: p99,
        over_budget_pct: over as f64 * 100.0 / n as f64,
        dropped_pct: dropped as f64 * 100.0 / n as f64,
    })
}

impl Summary {
    /// 計測の台本が読む1行（`TERACLAW_STAT` で始まる）。
    pub fn line(&self, label: &str) -> String {
        format!(
            "TERACLAW_STAT {label} frames={} avg_ms={:.2} max_ms={:.2} p99_ms={:.2} over_16_7_pct={:.2} over_25_pct={:.2}",
            self.frames,
            self.avg_ms,
            self.max_ms,
            self.p99_ms,
            self.over_budget_pct,
            self.dropped_pct
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_over_budget() {
        let s = summarize(&[16.6, 16.7, 17.5, 33.4]).expect("空でない");
        assert_eq!(s.frames, 4);
        assert!((s.max_ms - 33.4).abs() < 1e-9);
        assert!((s.over_budget_pct - 50.0).abs() < 1e-9);
        assert!((s.dropped_pct - 25.0).abs() < 1e-9);
    }

    #[test]
    fn empty_is_none() {
        assert!(summarize(&[]).is_none());
    }
}
