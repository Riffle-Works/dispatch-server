//! What a person does to their own account: leave a team, delete the
//! account, and read back what the account database holds about them.
//!
//! A team always keeps someone who can manage it, so leaving (or deleting
//! the account) is refused while the person is a team's only admin. Deleting
//! an account deletes its sign-in methods, so its handle and provider ids
//! are free for anyone afterwards.

use kernel::rpc::{ErrorKind, RpcError};
use rusqlite::Connection;
use serde_json::{Value, json};

use super::{Accounts, Role, Team};

/// What a refused leave or delete tells the person to do instead.
const HAND_OVER: &str = "make another member an admin first, or delete the team";

/// Whether `user` is the only admin of `team`.
fn only_admin(conn: &Connection, team: &str, user: &str) -> Result<bool, RpcError> {
    let (mine, admins): (i64, i64) = conn.query_row(
        "SELECT count(*) FILTER (WHERE user_id = ?2), count(*) FROM members
         WHERE team_id = ?1 AND role = 'admin'",
        (team, user),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(mine == 1 && admins == 1)
}

/// Drop a member and sign out their devices on the team; the rows signed
/// out.
pub(super) fn drop_member(conn: &Connection, team: &str, user: &str) -> Result<Vec<i64>, RpcError> {
    let mut stmt = conn
        .prepare("SELECT row FROM devices WHERE team_id = ?1 AND user_id = ?2 AND revoked = 0")?;
    let rows: Vec<i64> = stmt
        .query_map((team, user), |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    conn.execute(
        "DELETE FROM members WHERE team_id = ?1 AND user_id = ?2",
        (team, user),
    )?;
    conn.execute(
        "UPDATE devices SET revoked = 1 WHERE team_id = ?1 AND user_id = ?2",
        (team, user),
    )?;
    Ok(rows)
}

fn device_json(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "team": r.get::<_, String>(1)?,
        "client": r.get::<_, String>(2)?,
        "createdMs": r.get::<_, i64>(3)?,
        "lastSeenMs": r.get::<_, Option<i64>>(4)?,
        "signedOut": r.get::<_, bool>(5)?,
    }))
}

impl Accounts {
    /// `user` leaves `team` on their own; returns the device rows signed
    /// out. Refused while they are its only admin.
    pub fn leave_team(&self, team: &str, user: &str) -> Result<Vec<i64>, RpcError> {
        self.tx(|conn| {
            if super::teams::role_in(conn, team, user)?.is_none() {
                return Err(RpcError::not_found("no such team of yours"));
            }
            if only_admin(conn, team, user)? {
                return Err(RpcError::conflict(format!(
                    "you are this team's only admin, so it would have no one to manage it: \
                     {HAND_OVER}"
                )));
            }
            drop_member(conn, team, user)
        })
    }

    /// Make a member of `team` an admin. Only an admin may.
    pub fn make_admin(&self, team: &str, user: &str, by: &str) -> Result<(), RpcError> {
        self.tx(|conn| {
            if super::teams::role_in(conn, team, by)? != Some(Role::Admin) {
                return Err(RpcError::new(
                    ErrorKind::Forbidden,
                    "only a team's admins may do that",
                ));
            }
            let changed = conn.execute(
                "UPDATE members SET role = 'admin' WHERE team_id = ?1 AND user_id = ?2",
                (team, user),
            )?;
            if changed == 0 {
                return Err(RpcError::not_found("no such member of this team"));
            }
            Ok(())
        })
    }

    /// Delete `user`'s account: they leave every team, and their devices,
    /// browser sessions, device sign-in codes, sign-in methods and account
    /// row are deleted. Invites and teams that named them as maker or user
    /// keep the row but name `deleted` instead. Refused, naming the teams,
    /// while they are any team's only admin. Returns each team they left
    /// with the device rows signed out there.
    pub fn delete_account(&self, user: &str) -> Result<Vec<(String, Vec<i64>)>, RpcError> {
        let teams = self.teams_of(user)?;
        self.tx(|conn| {
            let mut sole = Vec::new();
            for (team, _) in &teams {
                if only_admin(conn, &team.id, user)? {
                    sole.push(team.name.clone());
                }
            }
            if !sole.is_empty() {
                return Err(RpcError::conflict(format!(
                    "you are the only admin of {}: for each, {HAND_OVER}",
                    sole.join(", ")
                )));
            }
            let mut left = Vec::new();
            for (team, _) in &teams {
                left.push((team.id.clone(), drop_member(conn, &team.id, user)?));
            }
            for sql in [
                // Device rows stay as signed-out placeholders: team homes map
                // keys by row number, and SQLite reuses a deleted top row's.
                "UPDATE devices SET user_id = 'deleted', token_hash = 'deleted:' || id,
                     client = '', created_ms = 0, last_seen_ms = NULL, revoked = 1
                 WHERE user_id = ?1",
                "DELETE FROM device_codes WHERE user_id = ?1",
                "DELETE FROM web_sessions WHERE user_id = ?1",
                "DELETE FROM identities WHERE user_id = ?1",
                "UPDATE invites SET created_by = 'deleted' WHERE created_by = ?1",
                "UPDATE invites SET used_by = 'deleted' WHERE used_by = ?1",
                "UPDATE teams SET created_by = 'deleted' WHERE created_by = ?1",
                "DELETE FROM users WHERE id = ?1",
            ] {
                conn.execute(sql, [user])?;
            }
            Ok(left)
        })
    }

    /// Everything the account database holds about `user` and no one else:
    /// the account, its sign-in methods, its teams and roles, and its
    /// devices (signed out or not). No secret or hash of one is included.
    pub fn account_data(&self, user: &str) -> Result<Value, RpcError> {
        let account = self
            .user(user)?
            .ok_or_else(|| RpcError::not_found("no such account"))?;
        let teams: Vec<Value> = self
            .teams_of(user)?
            .into_iter()
            .map(|(Team { id, name, .. }, role)| {
                json!({ "id": id, "name": name, "role": role.as_str() })
            })
            .collect();
        self.tx(|conn| {
            let (created_ms, sessions): (i64, i64) = conn.query_row(
                "SELECT created_ms, (SELECT count(*) FROM web_sessions WHERE user_id = ?1)
                 FROM users WHERE id = ?1",
                [user],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let mut stmt = conn.prepare(
                "SELECT provider, subject FROM identities WHERE user_id = ?1 ORDER BY provider",
            )?;
            let methods: Vec<Value> = stmt
                .query_map([user], |r| {
                    Ok(json!({ "provider": r.get::<_, String>(0)?,
                               "providerId": r.get::<_, String>(1)? }))
                })?
                .collect::<Result<_, _>>()?;
            let mut stmt = conn.prepare(
                "SELECT id, team_id, client, created_ms, last_seen_ms, revoked FROM devices
                 WHERE user_id = ?1 ORDER BY created_ms, row",
            )?;
            let devices: Vec<Value> = stmt
                .query_map([user], device_json)?
                .collect::<Result<_, _>>()?;
            Ok(json!({
                "account": {
                    "id": account.id,
                    "handle": account.login,
                    "name": account.name,
                    "createdMs": created_ms,
                },
                "signInMethods": methods,
                "browserSessions": sessions,
                "teams": teams,
                "devices": devices,
            }))
        })
    }

    /// Delete browser sessions and device sign-in codes that have expired;
    /// returns how many rows went. Nothing else is swept.
    pub fn sweep_expired(&self) -> Result<usize, RpcError> {
        let now = self.now();
        self.tx(|conn| {
            Ok(
                conn.execute("DELETE FROM web_sessions WHERE expires_ms <= ?1", [now])?
                    + conn.execute("DELETE FROM device_codes WHERE expires_ms <= ?1", [now])?,
            )
        })
    }
}
