//! Teams, their members and the invites that make new members.
//!
//! Removing a member signs out every one of their devices on the team in the
//! same transaction: from then on the link refuses them.

use kernel::rpc::RpcError;
use rusqlite::{Connection, OptionalExtension};

use super::{Accounts, User, hash_of, new_id, new_secret};

/// How long a membership invite works.
const INVITE_MS: i64 = 7 * 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub created_ms: i64,
}

/// What a member may do on the website: an admin invites, removes and pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Member,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Member => "member",
        }
    }

    fn parse(text: &str) -> Role {
        if text == "admin" {
            Role::Admin
        } else {
            Role::Member
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub user: User,
    pub role: Role,
    pub joined_ms: i64,
}

fn team_row(conn: &Connection, id: &str) -> Result<Option<Team>, RpcError> {
    Ok(conn
        .query_row(
            "SELECT id, name, created_ms FROM teams WHERE id = ?1",
            [id],
            |r| {
                Ok(Team {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    created_ms: r.get(2)?,
                })
            },
        )
        .optional()?)
}

fn role_in(conn: &Connection, team: &str, user: &str) -> Result<Option<Role>, RpcError> {
    let role: Option<String> = conn
        .query_row(
            "SELECT role FROM members WHERE team_id = ?1 AND user_id = ?2",
            (team, user),
            |r| r.get(0),
        )
        .optional()?;
    Ok(role.as_deref().map(Role::parse))
}

impl Accounts {
    /// Make a team with `founder` as its first admin.
    pub fn create_team(&self, name: &str, founder: &str) -> Result<Team, RpcError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(RpcError::invalid_params(
                "a team name is 1 to 80 characters",
            ));
        }
        let team = Team {
            id: new_id("team"),
            name: name.to_owned(),
            created_ms: self.now(),
        };
        self.tx(|conn| {
            conn.execute(
                "INSERT INTO teams (id, name, created_by, created_ms) VALUES (?1, ?2, ?3, ?4)",
                (&team.id, &team.name, founder, team.created_ms),
            )?;
            conn.execute(
                "INSERT INTO members (team_id, user_id, role, joined_ms) VALUES (?1, ?2, 'admin', ?3)",
                (&team.id, founder, team.created_ms),
            )?;
            Ok(())
        })?;
        Ok(team)
    }

    pub fn team(&self, id: &str) -> Result<Option<Team>, RpcError> {
        self.tx(|conn| team_row(conn, id))
    }

    /// Every team, for the server's own housekeeping.
    pub fn all_teams(&self) -> Result<Vec<String>, RpcError> {
        self.tx(|conn| {
            let mut stmt = conn.prepare("SELECT id FROM teams ORDER BY created_ms")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The teams `user` is in, with their role in each.
    pub fn teams_of(&self, user: &str) -> Result<Vec<(Team, Role)>, RpcError> {
        self.tx(|conn| {
            let mut stmt = conn.prepare(
                "SELECT t.id, t.name, t.created_ms, m.role FROM teams t
                 JOIN members m ON m.team_id = t.id WHERE m.user_id = ?1 ORDER BY t.created_ms",
            )?;
            let rows = stmt.query_map([user], |r| {
                Ok((
                    Team {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        created_ms: r.get(2)?,
                    },
                    Role::parse(&r.get::<_, String>(3)?),
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    pub fn role(&self, team: &str, user: &str) -> Result<Option<Role>, RpcError> {
        self.tx(|conn| role_in(conn, team, user))
    }

    pub fn members(&self, team: &str) -> Result<Vec<Member>, RpcError> {
        self.tx(|conn| {
            let mut stmt = conn.prepare(
                "SELECT u.id, u.login, u.name, m.role, m.joined_ms FROM members m
                 JOIN users u ON u.id = m.user_id WHERE m.team_id = ?1 ORDER BY m.joined_ms, m.rowid",
            )?;
            let rows = stmt.query_map([team], |r| {
                Ok(Member {
                    user: User {
                        id: r.get(0)?,
                        login: r.get(1)?,
                        name: r.get(2)?,
                    },
                    role: Role::parse(&r.get::<_, String>(3)?),
                    joined_ms: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Remove a member and sign out every one of their devices on the team.
    /// Returns the rows of the devices signed out. The last admin cannot be
    /// removed, so a team always has someone who can pay and invite.
    pub fn remove_member(&self, team: &str, user: &str) -> Result<Vec<i64>, RpcError> {
        self.tx(|conn| {
            if role_in(conn, team, user)? == Some(Role::Admin) {
                let admins: i64 = conn.query_row(
                    "SELECT count(*) FROM members WHERE team_id = ?1 AND role = 'admin'",
                    [team],
                    |r| r.get(0),
                )?;
                if admins <= 1 {
                    return Err(RpcError::conflict("a team keeps at least one admin"));
                }
            }
            let mut stmt = conn.prepare(
                "SELECT row FROM devices WHERE team_id = ?1 AND user_id = ?2 AND revoked = 0",
            )?;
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
        })
    }

    /// Make an invite to `team`; returns the token for its link. Works once.
    pub fn create_invite(&self, team: &str, by: &str, role: Role) -> Result<String, RpcError> {
        let token = new_secret();
        self.tx(|conn| {
            conn.execute(
                "INSERT INTO invites (token_hash, team_id, role, created_by, expires_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    hash_of(&token),
                    team,
                    role.as_str(),
                    by,
                    self.now() + INVITE_MS,
                ),
            )?;
            Ok(())
        })?;
        Ok(token)
    }

    /// The team an unused invite is for, to show before accepting.
    pub fn invite_team(&self, token: &str) -> Result<Option<Team>, RpcError> {
        self.tx(|conn| {
            let team: Option<String> = conn
                .query_row(
                    "SELECT team_id FROM invites WHERE token_hash = ?1 AND used_by IS NULL
                     AND expires_ms > ?2",
                    (hash_of(token), self.now()),
                    |r| r.get(0),
                )
                .optional()?;
            match team {
                Some(team) => team_row(conn, &team),
                None => Ok(None),
            }
        })
    }

    /// Accept an invite as `user`. A member already in the team keeps their
    /// role and the invite stays unused.
    pub fn accept_invite(&self, token: &str, user: &str) -> Result<Team, RpcError> {
        self.tx(|conn| {
            let row: Option<(String, String)> = conn
                .query_row(
                    "SELECT team_id, role FROM invites WHERE token_hash = ?1 AND used_by IS NULL
                     AND expires_ms > ?2",
                    (hash_of(token), self.now()),
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (team, role) = row.ok_or_else(|| {
                RpcError::not_found("this invite was used, has expired, or never existed")
            })?;
            if role_in(conn, &team, user)?.is_none() {
                conn.execute(
                    "UPDATE invites SET used_by = ?1 WHERE token_hash = ?2",
                    (user, hash_of(token)),
                )?;
                conn.execute(
                    "INSERT INTO members (team_id, user_id, role, joined_ms) VALUES (?1, ?2, ?3, ?4)",
                    (&team, user, &role, self.now()),
                )?;
            }
            team_row(conn, &team)?.ok_or_else(|| RpcError::not_found("that team is gone"))
        })
    }

    /// Forget a team's accounts rows: its members, invites, devices and
    /// codes. Its home directory is deleted by the caller.
    pub fn delete_team(&self, team: &str) -> Result<(), RpcError> {
        self.tx(|conn| {
            for sql in [
                "DELETE FROM members WHERE team_id = ?1",
                "DELETE FROM invites WHERE team_id = ?1",
                "DELETE FROM devices WHERE team_id = ?1",
                "DELETE FROM device_codes WHERE team_id = ?1",
                "DELETE FROM billing WHERE team_id = ?1",
                "DELETE FROM teams WHERE id = ?1",
            ] {
                conn.execute(sql, [team])?;
            }
            Ok(())
        })
    }

    /// Recreate a team with a known id, for an import onto a new server.
    pub fn import_team(&self, id: &str, name: &str) -> Result<Team, RpcError> {
        let team = Team {
            id: id.to_owned(),
            name: name.to_owned(),
            created_ms: self.now(),
        };
        self.tx(|conn| {
            conn.execute(
                "INSERT INTO teams (id, name, created_by, created_ms) VALUES (?1, ?2, 'import', ?3)",
                (&team.id, &team.name, team.created_ms),
            )
            .map_err(|_| RpcError::conflict(format!("team `{id}` is already here")))?;
            Ok(())
        })?;
        Ok(team)
    }
}
