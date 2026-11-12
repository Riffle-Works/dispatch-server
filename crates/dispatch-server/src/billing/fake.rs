//! A payment provider that calls nothing and remembers what it was asked,
//! for tests.

use std::sync::Mutex;

use super::{Billing, Pending};

#[derive(Debug, Default)]
pub struct FakeBilling {
    /// Every seat count set, as (subscription, seats).
    pub seats: Mutex<Vec<(String, u32)>>,
}

/// The signing secret the fake's webhooks use.
pub const SECRET: &str = "whsec_test";

impl Billing for FakeBilling {
    fn checkout<'a>(&'a self, team: &'a str, seats: u32, _: &'a str) -> Pending<'a, String> {
        Box::pin(async move { Ok(format!("https://checkout.invalid/{team}?seats={seats}")) })
    }

    fn portal<'a>(&'a self, customer: &'a str, _: &'a str) -> Pending<'a, String> {
        Box::pin(async move { Ok(format!("https://portal.invalid/{customer}")) })
    }

    fn set_seats<'a>(&'a self, subscription: &'a str, _: &'a str, seats: u32) -> Pending<'a, ()> {
        Box::pin(async move {
            self.seats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((subscription.to_owned(), seats));
            Ok(())
        })
    }

    fn webhook_secret(&self) -> &str {
        SECRET
    }
}
