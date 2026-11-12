//! Each team's order of preference for its lead: an admin puts devices
//! first; the rest follow in the order they signed in.

use kernel::rpc::{ErrorKind, RpcError};
use kernel::store::Migration;

use super::{Accounts, Role};

pub const MIGRATIONS: &[Migration] = &[Migration {
    id: "accounts/0002-lead-rank",
    sql: "ALTER TABLE devices ADD COLUMN lead_rank INTEGER;",
}];

impl Accounts {
    /// The team's signed-in devices by row, best lead first: those an admin
    /// put first, most recently put first, then the earliest signed in.
    pub fn lead_preference(&self, team: &str) -> Result<Vec<i64>, RpcError> {
        self.tx(|conn| {
            let mut stmt = conn.prepare(
                "SELECT row FROM devices WHERE team_id = ?1 AND revoked = 0
                 ORDER BY lead_rank IS NULL, lead_rank, created_ms, row",
            )?;
            let rows = stmt.query_map([team], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Put one device first in the team's order of preference for its
    /// lead. Only a team admin may.
    pub fn prefer_lead(&self, team: &str, device: &str, by: &str) -> Result<(), RpcError> {
        if self.role(team, by)? != Some(Role::Admin) {
            return Err(RpcError::new(
                ErrorKind::Forbidden,
                "only a team's admins may do that",
            ));
        }
        self.tx(|conn| {
            let first: i64 = conn.query_row(
                "SELECT COALESCE(MIN(lead_rank), 0) FROM devices WHERE team_id = ?1",
                [team],
                |r| r.get(0),
            )?;
            let changed = conn.execute(
                "UPDATE devices SET lead_rank = ?1 WHERE team_id = ?2 AND id = ?3 AND revoked = 0",
                (first - 1, team, device),
            )?;
            if changed == 0 {
                return Err(RpcError::not_found("no such device on this team"));
            }
            Ok(())
        })
    }
}
