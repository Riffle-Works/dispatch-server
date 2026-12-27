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
        self.take_many(1, now)
    }

    /// Take `cost` tokens at `now`, or none and false when there are fewer.
    pub fn take_many(&mut self, cost: u32, now: i64) -> bool {
        let elapsed = i32::try_from((now - self.at_ms).max(0)).unwrap_or(i32::MAX);
        self.tokens = (self.tokens + f64::from(elapsed) * self.per_ms).min(self.burst);
        self.at_ms = now;
        let cost = f64::from(cost);
        if self.tokens >= cost {
            self.tokens -= cost;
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

    #[test]
    fn a_dear_message_waits_for_its_whole_price_and_spends_nothing_until_then() {
        let mut b = Bucket::new(10, 3, 0);
        assert!(b.take_many(2, 0));
        assert!(!b.take_many(2, 0) && !b.take_many(2, 99));
        assert!(b.take_many(2, 100), "the refusals left the third token");
        assert!(!b.take_many(4, 10_000), "never more than the burst");
    }
}
