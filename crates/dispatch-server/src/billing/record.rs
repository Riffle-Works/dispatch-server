//! A team's billing record in the account database.

use kernel::rpc::RpcError;
use rusqlite::OptionalExtension;

use crate::accounts::Accounts;

/// What the server knows of a team's subscription, from Stripe's webhooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub customer: Option<String>,
    pub subscription: Option<String>,
    /// The subscription item whose quantity is the seat count.
    pub item: Option<String>,
    pub paid_seats: u32,
    /// Stripe's subscription status (`active`, `past_due`, `canceled`, …),
    /// or `none`.
    pub status: String,
    pub status_since_ms: Option<i64>,
    pub over_since_ms: Option<i64>,
}

/// A change a webhook reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Checkout finished: the team's customer.
    Customer { team: String, customer: String },
    /// A subscription was made or changed.
    Subscription {
        team: String,
        subscription: String,
        item: String,
        seats: u32,
        status: String,
    },
    /// A subscription ended.
    Ended { team: String },
}

impl Accounts {
    pub fn billing(&self, team: &str) -> Result<Record, RpcError> {
        self.tx(|conn| {
            Ok(conn
                .query_row(
                    "SELECT customer, subscription, item, paid_seats, status, status_since_ms,
                            over_since_ms FROM billing WHERE team_id = ?1",
                    [team],
                    |r| {
                        Ok(Record {
                            customer: r.get(0)?,
                            subscription: r.get(1)?,
                            item: r.get(2)?,
                            paid_seats: r.get(3)?,
                            status: r.get(4)?,
                            status_since_ms: r.get(5)?,
                            over_since_ms: r.get(6)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or_else(|| Record {
                    status: "none".into(),
                    ..Record::default()
                }))
        })
    }

    /// Note when the team was first seen past its seats, or clear it.
    pub fn set_over_since(&self, team: &str, since: Option<i64>) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute(
                "INSERT INTO billing (team_id, over_since_ms) VALUES (?1, ?2)
                 ON CONFLICT (team_id) DO UPDATE SET over_since_ms = excluded.over_since_ms",
                (team, since),
            )?;
            Ok(())
        })
    }

    /// Apply what a webhook reported. A team that no longer exists is
    /// ignored.
    pub fn apply_billing(&self, change: &Change) -> Result<(), RpcError> {
        let now = self.now();
        self.tx(|conn| {
            let team = match change {
                Change::Customer { team, .. }
                | Change::Subscription { team, .. }
                | Change::Ended { team } => team,
            };
            let exists: Option<i64> = conn
                .query_row("SELECT 1 FROM teams WHERE id = ?1", [team], |r| r.get(0))
                .optional()?;
            if exists.is_none() {
                return Ok(());
            }
            conn.execute("INSERT OR IGNORE INTO billing (team_id) VALUES (?1)", [team])?;
            match change {
                Change::Customer { customer, .. } => {
                    conn.execute(
                        "UPDATE billing SET customer = ?1 WHERE team_id = ?2",
                        (customer, team),
                    )?;
                }
                Change::Subscription {
                    subscription,
                    item,
                    seats,
                    status,
                    ..
                } => {
                    conn.execute(
                        "UPDATE billing SET subscription = ?1, item = ?2, paid_seats = ?3,
                             status_since_ms = CASE WHEN status = ?4 THEN status_since_ms ELSE ?5 END,
                             status = ?4
                         WHERE team_id = ?6",
                        (subscription, item, seats, status, now, team),
                    )?;
                }
                Change::Ended { .. } => {
                    conn.execute(
                        "UPDATE billing SET status = 'canceled', paid_seats = 0, status_since_ms = ?1
                         WHERE team_id = ?2",
                        (now, team),
                    )?;
                }
            }
            Ok(())
        })
    }
}
