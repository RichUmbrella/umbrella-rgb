// SPDX-License-Identifier: GPL-2.0-or-later
//! Per-device write rate limiting.

use std::time::{Duration, Instant};

/// Keeps writes to one controller at least `interval` apart.
#[derive(Debug)]
pub struct Throttle {
    interval: Duration,
    last: Option<Instant>,
}

impl Throttle {
    pub fn new(min_interval_ms: u32) -> Self {
        Throttle { interval: Duration::from_millis(min_interval_ms as u64), last: None }
    }

    /// For effect frames: true if a write may happen now (and records it).
    /// Frames that come too fast are skipped, never queued.
    pub fn try_acquire(&mut self) -> bool {
        let now = Instant::now();
        match self.last {
            Some(t) if now.duration_since(t) < self.interval => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }

    /// For state changes that must not be dropped: wait until allowed.
    pub fn acquire_blocking(&mut self) {
        if let Some(t) = self.last {
            let since = t.elapsed();
            if since < self.interval {
                std::thread::sleep(self.interval - since);
            }
        }
        self.last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_fast_frames() {
        let mut t = Throttle::new(50);
        assert!(t.try_acquire());
        assert!(!t.try_acquire());
        std::thread::sleep(Duration::from_millis(55));
        assert!(t.try_acquire());
    }

    #[test]
    fn blocking_waits() {
        let mut t = Throttle::new(30);
        t.acquire_blocking();
        let s = Instant::now();
        t.acquire_blocking();
        assert!(s.elapsed() >= Duration::from_millis(25));
    }
}
