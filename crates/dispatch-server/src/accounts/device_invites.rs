//! Device sign-in for a core that is joining a team by invite, and for a
//! person with no team yet.
//!
//! A core's team invite is filed in its team's home by id (`team.putInvite`).
//! The server notes which of its teams that id belongs to, as its SHA-256,
//! until it is taken or expires. A core that signs in to join sends the id
//! with its code; the person who approves that code is made a member of the
//! invite's team in the same step, and the device is bound to it. The team
//! always comes from the filed invite, never from what a form says.

use kernel::rpc::RpcError;
use kernel::store::Migration;
use rusqlite::OptionalExtension;

use super::devices::normal;
use super::teams::{Team, role_in, team_row};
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
    /// Note that the core invite `id`, filed in `team`'s home, works until
    /// `expires_ms`. Forgets invites already past their time.
    pub fn file_core_invite(&self, id: &str, team: &str, expires_ms: i64) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute(
                "DELETE FROM core_invites WHERE expires_ms <= ?1",
                [self.now()],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO core_invites (id_hash, team_id, expires_ms)
                 VALUES (?1, ?2, ?3)",
                (hash_of(id), team, expires_ms),
            )?;
            Ok(())
        })
    }

    /// Forget the core invite `id`: it was taken.
    pub fn forget_core_invite(&self, id: &str) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute("DELETE FROM core_invites WHERE id_hash = ?1", [hash_of(id)])?;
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

    /// The signed-in person approves a code that came with an invite: they
    /// join the invite's team if they are not in it, and the device is
    /// bound to that team. Returns the team.
    pub fn approve_invited_code(&self, code: &str, user: &str) -> Result<Team, RpcError> {
        let CodeInvite::Team(team) = self.code_invite(code)? else {
            return Err(RpcError::not_found(
                "this invite was used or has expired; ask for a new one",
            ));
        };
        self.tx(|conn| {
            if role_in(conn, &team.id, user)?.is_none() {
                conn.execute(
                    "INSERT INTO members (team_id, user_id, role, joined_ms)
                     VALUES (?1, ?2, 'member', ?3)",
                    (&team.id, user, self.now()),
                )?;
            }
            Ok(())
        })?;
        self.approve_code(code, user, &team.id)?;
        Ok(team)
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
