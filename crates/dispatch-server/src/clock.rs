//! The server's clock, replaceable in tests so expiry and silence are
//! checked without sleeping.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// Milliseconds since the Unix epoch: the real clock, or one a test moves.
#[derive(Debug, Clone, Default)]
pub struct Clock {
    fixed: Option<Arc<AtomicI64>>,
}

impl Clock {
    /// The system clock.
    pub fn system() -> Clock {
        Clock { fixed: None }
    }

    /// A clock that stands at `ms` until moved.
    pub fn at(ms: i64) -> Clock {
        Clock {
            fixed: Some(Arc::new(AtomicI64::new(ms))),
        }
    }

    pub fn now(&self) -> i64 {
        match &self.fixed {
            Some(at) => at.load(Ordering::SeqCst),
            None => kernel::now_ms(),
        }
    }

    /// Move a test clock forward. The system clock ignores it.
    pub fn advance(&self, ms: i64) {
        if let Some(at) = &self.fixed {
            at.fetch_add(ms, Ordering::SeqCst);
        }
    }
}
