use std::collections::VecDeque;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(5);
const SLOT: Duration = Duration::from_millis(100);

/// Average speed over the last five seconds.
#[derive(Default)]
pub struct Speed(VecDeque<(Instant, u64)>);

impl Speed {
    pub fn add(&mut self, bytes: u64) {
        self.add_at(Instant::now(), bytes);
    }

    pub fn bytes_per_sec(&self) -> f64 {
        self.at(Instant::now())
    }

    fn add_at(&mut self, now: Instant, bytes: u64) {
        match self.0.back_mut() {
            Some((start, sum)) if now - *start < SLOT => *sum += bytes,
            _ => self.0.push_back((now, bytes)),
        }
        while self.0.front().is_some_and(|(start, _)| now - *start > WINDOW) {
            self.0.pop_front();
        }
    }

    fn at(&self, now: Instant) -> f64 {
        let Some((first, _)) = self.0.front() else { return 0.0 };
        // A floor, so the first few bytes don't look infinitely fast.
        let time = (now - *first).max(Duration::from_millis(500));
        self.0.iter().map(|(_, bytes)| *bytes).sum::<u64>() as f64 / time.as_secs_f64()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_recent_speed_and_forgets_the_old() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut speed = Speed::default();
        assert_eq!(speed.at(start), 0.0);
        for s in 0..20 {
            speed.add_at(at(s), 100);
        }
        for s in 20..40 {
            speed.add_at(at(s), 1000);
        }
        let now = speed.at(at(39));
        assert!((1000.0..=1200.0).contains(&now), "{now}");
    }
}
