//! Seats and payment. Filled in by step 11; the table lives in the account
//! database.

use kernel::store::Migration;

pub const MIGRATIONS: &[Migration] = &[Migration {
    id: "billing/0001",
    sql: "CREATE TABLE billing (team_id TEXT PRIMARY KEY, customer TEXT, subscription TEXT,
                                item TEXT, paid_seats INTEGER NOT NULL DEFAULT 0,
                                status TEXT NOT NULL DEFAULT 'none',
                                status_since_ms INTEGER, over_since_ms INTEGER);",
}];
