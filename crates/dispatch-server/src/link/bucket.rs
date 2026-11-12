//! A token bucket: how many messages a connection may send.

/// `burst` messages at once, refilled at `per_s` a second.
#[derive(Debug, Clone)]
pub struct Bucket {
    tokens: f64,
    burst: f64,
    per_ms: f64,
    at_ms: i64,
}

impl Bucket {
    pub fn new(per_s: u32, burst: u32, now: i64) -> Bucket {
        Bucket {
            tokens: f64::from(burst),
            burst: f64::from(burst),
            per_ms: f64::from(per_s) / 1000.0,
            at_ms: now,
        }
    }

    /// Take one token at `now`; false when there is none.
    pub fn take(&mut self, now: i64) -> bool {
        let elapsed = i32::try_from((now - self.at_ms).max(0)).unwrap_or(i32::MAX);
        self.tokens = (self.tokens + f64::from(elapsed) * self.per_ms).min(self.burst);
        self.at_ms = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_allowed_then_the_rate() {
        let mut b = Bucket::new(10, 3, 0);
        assert!(b.take(0) && b.take(0) && b.take(0));
        assert!(!b.take(0), "the burst is spent");
        assert!(!b.take(50));
        assert!(b.take(100), "one token per 100ms at 10/s");
    }
}
