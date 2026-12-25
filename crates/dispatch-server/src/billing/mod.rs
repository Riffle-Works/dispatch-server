//! Seats and payment.
//!
//! Seats are counted from members. A hosted team pays per seat through a
//! Stripe subscription whose quantity follows its member count, and is zero
//! while the team is within the free size; a self-hosted server has no billing and no seat limit. Paying is never tied
//! to reading, and nothing is ever deleted for not paying: a team past its
//! seats, or whose payment stopped, is told; after a grace period its cores
//! may read and export but not add content until it pays.

pub mod fake;
pub mod record;
pub mod standing;
pub mod stripe;
pub mod webhook;

use std::future::Future;
use std::pin::Pin;

use kernel::store::Migration;

pub use record::Record;
pub use standing::{Standing, billed_seats, standing};

pub const MIGRATIONS: &[Migration] = &[Migration {
    id: "billing/0001",
    sql: "CREATE TABLE billing (team_id TEXT PRIMARY KEY, customer TEXT, subscription TEXT,
                                item TEXT, paid_seats INTEGER NOT NULL DEFAULT 0,
                                status TEXT NOT NULL DEFAULT 'none',
                                status_since_ms INTEGER, over_since_ms INTEGER);",
}];

/// A future a payment provider returns.
pub type Pending<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// A payment provider: Stripe, or a fake in tests.
pub trait Billing: Send + Sync + std::fmt::Debug {
    /// Where to send an admin to subscribe `team` for `seats` seats, under
    /// the terms at `terms_url`.
    fn checkout<'a>(
        &'a self,
        team: &'a str,
        seats: u32,
        return_url: &'a str,
        terms_url: &'a str,
    ) -> Pending<'a, String>;
    /// Where an admin manages payment for an existing customer.
    fn portal<'a>(&'a self, customer: &'a str, return_url: &'a str) -> Pending<'a, String>;
    /// Set a subscription's seat count, prorated. Zero keeps the
    /// subscription and charges nothing.
    fn set_seats<'a>(&'a self, subscription: &'a str, item: &'a str, seats: u32)
    -> Pending<'a, ()>;
    /// Cancel a subscription now, not at the end of its period.
    fn cancel<'a>(&'a self, subscription: &'a str) -> Pending<'a, ()>;
    /// The secret webhook signatures are made with.
    fn webhook_secret(&self) -> &str;
}
