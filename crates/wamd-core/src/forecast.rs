//! "At this rate, C: will be full around 14 March" — only when the trend is steady enough.
//!
//! Follows the approach in Chamness, "Capacity Forecasting in a Backup Storage Environment"
//! (LISA 2011): fit a straight line to recent daily usage and say nothing unless the fit is
//! good. A sudden jump (a big game install) starts a fresh window.

use serde::Serialize;

use crate::store::Sample;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forecast {
    /// Unix time when the drive is expected to be full.
    pub full_at: i64,
    /// Average growth per day in bytes.
    pub per_day: f64,
    pub days_used: usize,
    pub r2: f64,
}

const DAY: i64 = 86_400;
const MIN_DAYS: usize = 15;
const MIN_R2: f64 = 0.90;
/// A jump bigger than this between two days resets the window.
const JUMP: i64 = 8 << 30;

/// One point per day (the last sample of that day): (unix day, used bytes).
fn daily(samples: &[Sample]) -> Vec<(f64, f64)> {
    let mut out: Vec<(i64, u64)> = Vec::new();
    for s in samples {
        let day = s.at / DAY;
        let used = s.total.saturating_sub(s.free);
        match out.last_mut() {
            Some(last) if last.0 == day => last.1 = used,
            _ => out.push((day, used)),
        }
    }
    // Start after the last big jump.
    let mut start = 0;
    for i in 1..out.len() {
        if (out[i].1 as i64 - out[i - 1].1 as i64).abs() > JUMP {
            start = i;
        }
    }
    out[start..].iter().map(|&(d, u)| (d as f64, u as f64)).collect()
}

pub fn forecast(samples: &[Sample]) -> Option<Forecast> {
    let total = samples.last()?.total as f64;
    let pts = daily(samples);
    if pts.len() < MIN_DAYS {
        return None;
    }
    let pts = &pts[pts.len().saturating_sub(60)..];
    let n = pts.len() as f64;
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let syy: f64 = pts.iter().map(|p| (p.1 - my).powi(2)).sum();
    if sxx == 0.0 || syy == 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    let intercept = my - slope * mx;
    let r2 = (sxy * sxy) / (sxx * syy);
    if slope <= 0.0 || r2 < MIN_R2 {
        return None;
    }
    let (last_x, last_y) = *pts.last()?;
    let fitted = slope * last_x + intercept;
    if (last_y - fitted).abs() > 0.05 * total {
        return None;
    }
    let days_left = (total - last_y) / slope;
    if !(0.0..3650.0).contains(&days_left) {
        return None;
    }
    let last_at = samples.last()?.at;
    Some(Forecast { full_at: last_at + (days_left * DAY as f64) as i64, per_day: slope, days_used: pts.len(), r2 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(f: impl Fn(i64) -> u64, days: i64) -> Vec<Sample> {
        (0..days).map(|d| Sample { at: 1_800_000_000 + d * DAY, total: 500 << 30, free: (500u64 << 30) - f(d) }).collect()
    }

    #[test]
    fn steady_growth_gets_a_date() {
        let s = series(|d| (300u64 << 30) + d as u64 * (1 << 30), 30);
        let f = forecast(&s).unwrap();
        assert!((f.per_day - (1u64 << 30) as f64).abs() < 1.0e6);
        // 300 + 29 used on day 29, 171 GB left at 1 GB a day.
        assert_eq!(((f.full_at - s.last().unwrap().at) as f64 / DAY as f64).round(), 171.0);
    }

    #[test]
    fn noisy_or_short_series_say_nothing() {
        assert!(forecast(&series(|d| (300u64 << 30) + d as u64 * (1 << 30), 10)).is_none());
        let noisy = series(|d| (300u64 << 30) + if d % 2 == 0 { 5u64 << 30 } else { 0 }, 30);
        assert!(forecast(&noisy).is_none());
        let shrinking = series(|d| (300u64 << 30) - d as u64 * (1 << 30), 30);
        assert!(forecast(&shrinking).is_none());
    }
}
