//! G2 report pace is a protocol value. Measure actual arrival times separately.
use std::{collections::VecDeque, fmt, str::FromStr, time::Duration};
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "u32")]
pub struct Pace(u32);

impl Pace {
    pub const FASTEST: Self = Self(100);
    pub fn code(self) -> u32 {
        self.0
    }
    pub fn all() -> impl Iterator<Item = Self> {
        (1..=10).map(|i| Self(i * 100))
    }
}

impl TryFrom<u32> for Pace {
    type Error = &'static str;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::all()
            .find(|p| p.code() == value)
            .ok_or("Use a G2 pace from 100 to 1000 in steps of 100")
    }
}

impl FromStr for Pace {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let digits = s.strip_prefix(['P', 'p']).unwrap_or(s);
        digits
            .parse::<u32>()
            .map_err(|_| "Expected a pacing code such as 100 or P100")?
            .try_into()
    }
}

impl fmt::Display for Pace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "P{}", self.0)
    }
}

#[derive(Default)]
pub struct Timing {
    first: Option<Instant>,
    last: Option<Instant>,
    gaps: Vec<Duration>,
}

impl Timing {
    pub fn record(&mut self, at: Instant) {
        if let Some(last) = self.last {
            self.gaps.push(at - last);
        }
        self.first.get_or_insert(at);
        self.last = Some(at);
    }

    pub fn samples(&self) -> usize {
        self.gaps.len() + usize::from(self.first.is_some())
    }

    pub fn report(&self, pace: Pace) -> String {
        let mut gaps = self.gaps.clone();
        gaps.sort_unstable();
        let Some(elapsed) = self
            .last
            .zip(self.first)
            .map(|(b, a)| b - a)
            .filter(|d| !d.is_zero())
        else {
            return format!("{pace}: {} samples, insufficient data", self.samples());
        };
        let hz = (self.samples() - 1) as f64 / elapsed.as_secs_f64();
        let ms = |n: usize| gaps[n].as_secs_f64() * 1000.;
        let median = (ms(gaps.len() / 2) + ms((gaps.len() - 1) / 2)) / 2.;
        format!(
            "{pace}: {} samples over {:.3} s, {hz:.3} Hz, median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
            self.samples(),
            elapsed.as_secs_f64(),
            median,
            ms((95 * gaps.len()).div_ceil(100) - 1),
            ms(gaps.len() - 1)
        )
    }
}

/// Only timestamps are retained. Compute the sensor rate before any slow
/// consumer coalesces frames. A sliding window keeps the UI stable.
#[derive(Default)]
pub struct Meter {
    times: VecDeque<Instant>,
    start: Option<Instant>,
    count: u64,
}

#[derive(serde::Deserialize, Debug, Clone, Copy, serde::Serialize)]
pub struct Rate {
    pub count: u64,
    pub elapsed_ms: u64,
    pub hz: Option<f64>,
}

impl Meter {
    pub fn record(&mut self, now: Instant) -> Rate {
        self.count += 1;
        let elapsed = now - *self.start.get_or_insert(now);
        self.times.push_back(now);
        while self.times.len() > 2 && now - self.times[1] >= Duration::from_secs(5) {
            self.times.pop_front();
        }
        let span = now - self.times[0];
        let hz = (self.times.len() >= 3 && !span.is_zero())
            .then(|| (self.times.len() - 1) as f64 / span.as_secs_f64());
        Rate {
            count: self.count,
            elapsed_ms: elapsed.as_millis() as u64,
            hz,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_public_paces_only() {
        for pace in Pace::all() {
            assert_eq!(pace.to_string().parse(), Ok(pace));
            assert_eq!(
                serde_json::from_str::<Pace>(&pace.code().to_string()).unwrap(),
                pace
            );
        }
        for value in ["0", "50", "99", "101", "1100", "PP100", "p0", "10.0"] {
            assert!(value.parse::<Pace>().is_err());
            assert!(serde_json::from_str::<Pace>(value).is_err());
        }
    }

    #[test]
    fn sensor_rate_excludes_startup_and_counts_intervals() {
        let mut timing = Timing::default();
        let mut meter = Meter::default();
        let start = Instant::now();
        for n in 0..=100 {
            let now = start + Duration::from_millis(100 * n);
            timing.record(now);
            let r = meter.record(now);
            assert_eq!(r.count, n + 1);
            assert_eq!(r.elapsed_ms, 100 * n);
            assert_eq!(r.hz, if n < 2 { None } else { Some(10.) });
        }
        assert_eq!(meter.times.len(), 51);
        assert!(
            timing
                .report(Pace::FASTEST)
                .contains("101 samples over 10.000 s, 10.000 Hz")
        );
        assert!(meter.record(start + Duration::from_secs(20)).hz.is_none());
    }
}
