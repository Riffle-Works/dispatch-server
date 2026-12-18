//! Device sign-in for a core that is joining a team by invite, and for a
//! person with no team yet.
//!
//! A core's team invite is filed in its team's home by id (`team.putInvite`).
//! The server notes which of its teams that id belongs to, as its SHA-256,
//! until it is taken or expires. A core that signs in to join sends the id
//! with its code; the person who approves that code is made a member of the
//! invite's team in the same step, and the device is bound to it. The team
//! always comes from the filed invite, never from what a form says.
//!
//! As on the website, only a team's admins make invites that admit people:
//! an invite a member's core files is kept in the home (the core's own
//! invite still works for a device whose person is already in the team)
//! but admits nobody new. An invite admits one person, in the same
//! transaction that claims a still-waiting code; it lasts at most as long
//! as a website invite.

use kernel::rpc::RpcError;
use kernel::store::Migration;
use rusqlite::OptionalExtension;

use super::devices::normal;
use super::teams::{INVITE_MS, Role, Team, role_in, team_row};
use super::{Accounts, hash_of};

pub const MIGRATIONS: &[Migration] = &[Migration {
    id: "accounts/0003-device-invites",
    sql: "CREATE TABLE core_invites (id_hash TEXT PRIMARY KEY, team_id TEXT NOT NULL,
                                     expires_ms INTEGER NOT NULL);
          ALTER TABLE device_codes ADD COLUMN invite_hash TEXT;",
}];

/// What a waiting code's invite says about where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeInvite {
    /// The code came with no invite: the person picks among their teams.
    None,
    /// The code joins this team.
    Team(Team),
    /// The code came with an invite this server no longer has: used,
    /// expired, or never filed here.
    Gone,
}

impl Accounts {
    /// Note that the core invite `id`, filed in `team`'s home by a device
    /// of `user`, works until `expires_ms` (a week at most). Filed only for
    /// an admin of `team`, and never moved from the team it was filed for.
    /// Forgets invites already past their time.
    pub fn file_core_invite(
        &self,
        id: &str,
        team: &str,
        user: &str,
        expires_ms: i64,
    ) -> Result<(), RpcError> {
        self.tx(|conn| {
            let now = self.now();
            conn.execute("DELETE FROM core_invites WHERE expires_ms <= ?1", [now])?;
            if role_in(conn, team, user)? != Some(Role::Admin) {
                return Ok(());
            }
            conn.execute(
                "INSERT INTO core_invites (id_hash, team_id, expires_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT (id_hash) DO NOTHING",
                (hash_of(id), team, expires_ms.min(now + INVITE_MS)),
            )?;
            Ok(())
        })
    }

    /// Forget the core invite `id` of `team`: it was taken there.
    pub fn forget_core_invite(&self, id: &str, team: &str) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute(
                "DELETE FROM core_invites WHERE id_hash = ?1 AND team_id = ?2",
                (hash_of(id), team),
            )?;
            Ok(())
        })
    }

    /// A core asks to sign in, calling itself `client`, perhaps to join the
    /// team whose invite id is `invite`.
    pub fn start_device_code_for(
        &self,
        client: &str,
        invite: Option<&str>,
    ) -> Result<super::DeviceCode, RpcError> {
        let code = self.start_device_code(client)?;
        if let Some(id) = invite.filter(|id| !id.is_empty()) {
            self.tx(|conn| {
                conn.execute(
                    "UPDATE device_codes SET invite_hash = ?1 WHERE user_code = ?2",
                    (hash_of(id), &code.user_code),
                )?;
                Ok(())
            })?;
        }
        Ok(code)
    }

    /// Where a waiting code's invite takes it.
    pub fn code_invite(&self, code: &str) -> Result<CodeInvite, RpcError> {
        self.tx(|conn| {
            let invite: Option<Option<String>> = conn
                .query_row(
                    "SELECT invite_hash FROM device_codes WHERE user_code = ?1",
                    [normal(code)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(Some(invite)) = invite else {
                return Ok(CodeInvite::None);
            };
            let team: Option<String> = conn
                .query_row(
                    "SELECT team_id FROM core_invites WHERE id_hash = ?1 AND expires_ms > ?2",
                    (&invite, self.now()),
                    |r| r.get(0),
                )
                .optional()?;
            Ok(match team {
                Some(team) => team_row(conn, &team)?.map_or(CodeInvite::Gone, CodeInvite::Team),
                None => CodeInvite::Gone,
            })
        })
    }

    /// The signed-in person approves a code that came with an invite: in
    /// one transaction the waiting code is bound to the invite's team, the
    /// person joins it if they are not in it, and the invite is used up.
    /// A code that is not waiting (denied, expired, approved) grants
    /// nothing. Returns the team.
    pub fn approve_invited_code(&self, code: &str, user: &str) -> Result<Team, RpcError> {
        self.tx(|conn| {
            let now = self.now();
            let invite: Option<Option<String>> = conn
                .query_row(
                    "SELECT invite_hash FROM device_codes WHERE user_code = ?1",
                    [normal(code)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(Some(invite)) = invite else {
                return Err(RpcError::not_found(
                    "no device is waiting with that code; it may have expired",
                ));
            };
            let spent = || {
                RpcError::not_found(
                    "this invite was already used or has expired; ask for a new one",
                )
            };
            let team: String = conn
                .query_row(
                    "SELECT team_id FROM core_invites WHERE id_hash = ?1 AND expires_ms > ?2",
                    (&invite, now),
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(spent)?;
            let team = team_row(conn, &team)?.ok_or_else(spent)?;
            let waiting = conn.execute(
                "UPDATE device_codes SET user_id = ?1, team_id = ?2
                 WHERE user_code = ?3 AND user_id IS NULL AND denied = 0 AND claimed = 0
                 AND expires_ms > ?4",
                (user, &team.id, normal(code), now),
            )?;
            if waiting == 0 {
                return Err(RpcError::not_found(
                    "no device is waiting with that code; it may have expired",
                ));
            }
            if role_in(conn, &team.id, user)?.is_none() {
                conn.execute(
                    "INSERT INTO members (team_id, user_id, role, joined_ms)
                     VALUES (?1, ?2, 'member', ?3)",
                    (&team.id, user, now),
                )?;
            }
            conn.execute("DELETE FROM core_invites WHERE id_hash = ?1", [&invite])?;
            Ok(team)
        })
    }

    /// A person with no team names one as they approve a code: the team
    /// is made with them as its admin, and the device bound to it.
    pub fn approve_code_with_new_team(
        &self,
        code: &str,
        user: &str,
        name: &str,
    ) -> Result<Team, RpcError> {
        if !self.teams_of(user)?.is_empty() {
            return Err(RpcError::conflict(
                "you are already on a team; pick it instead of making another",
            ));
        }
        if self.pending_code(code)?.is_none() {
            return Err(RpcError::not_found(
                "no device is waiting with that code; it may have expired",
            ));
        }
        let team = self.create_team(name, user)?;
        self.approve_code(code, user, &team.id)?;
        Ok(team)
    }
}
