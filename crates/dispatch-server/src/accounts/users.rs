//! People and the ways they sign in.
//!
//! One person is one account. Each sign-in method (a GitHub account, a Linear
//! user) is an identity pointing at it; signing in with a second method while
//! signed in links it, so either way lands on the same account. Accounts are
//! never merged: an identity another account holds is refused, naming it.

use kernel::rpc::RpcError;
use rusqlite::{Connection, OptionalExtension};

use super::{Accounts, hash_of, new_id, new_secret};

/// How long a browser session lasts.
const WEB_SESSION_MS: i64 = 30 * 86_400_000;

/// Someone signing in, as their provider reported them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// `github` or `linear` (or `dev` on a local server).
    pub provider: String,
    /// The provider's stable id for them: GitHub's numeric id, Linear's UUID.
    pub subject: String,
    /// Their login or display name, the start of their handle here.
    pub login: String,
    pub name: Option<String>,
}

/// An account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: String,
    /// A handle, fixed at first sign-in and never handed on.
    pub login: String,
    pub name: Option<String>,
}

/// A login as a handle: lowercase, handle characters only.
pub fn handle_of(login: &str) -> String {
    let lowered: String = login
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    lowered
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(39)
        .collect()
}

fn user_row(conn: &Connection, id: &str) -> Result<Option<User>, RpcError> {
    Ok(conn
        .query_row(
            "SELECT id, login, name FROM users WHERE id = ?1",
            [id],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    login: r.get(1)?,
                    name: r.get(2)?,
                })
            },
        )
        .optional()?)
}

fn holder(conn: &Connection, identity: &Identity) -> Result<Option<String>, RpcError> {
    Ok(conn
        .query_row(
            "SELECT user_id FROM identities WHERE provider = ?1 AND subject = ?2",
            (&identity.provider, &identity.subject),
            |r| r.get(0),
        )
        .optional()?)
}

/// A handle nobody holds: the wanted one, or it with a random suffix.
fn free_handle(conn: &Connection, wanted: &str) -> Result<String, RpcError> {
    let base = match handle_of(wanted) {
        h if h.is_empty() => "user".to_owned(),
        h => h,
    };
    let mut handle = base.clone();
    loop {
        let taken: Option<i64> = conn
            .query_row("SELECT 1 FROM users WHERE login = ?1", [&handle], |r| {
                r.get(0)
            })
            .optional()?;
        if taken.is_none() {
            return Ok(handle);
        }
        let prefix: String = base.chars().take(28).collect();
        handle = format!("{prefix}-{}", kernel::random_hex(3));
    }
}

impl Accounts {
    /// The account an identity signs in to, made on its first sign-in.
    pub fn sign_in(&self, identity: &Identity) -> Result<User, RpcError> {
        self.tx(|conn| {
            if let Some(id) = holder(conn, identity)? {
                if identity.name.is_some() {
                    conn.execute(
                        "UPDATE users SET name = ?1 WHERE id = ?2",
                        (&identity.name, &id),
                    )?;
                }
                return user_row(conn, &id)?
                    .ok_or_else(|| RpcError::internal("an identity without its account"));
            }
            let user = User {
                id: new_id("usr"),
                login: free_handle(conn, &identity.login)?,
                name: identity.name.clone(),
            };
            conn.execute(
                "INSERT INTO users (id, login, name, created_ms) VALUES (?1, ?2, ?3, ?4)",
                (&user.id, &user.login, &user.name, self.now()),
            )?;
            conn.execute(
                "INSERT INTO identities (provider, subject, user_id) VALUES (?1, ?2, ?3)",
                (&identity.provider, &identity.subject, &user.id),
            )?;
            Ok(user)
        })
    }

    /// Add a sign-in method to an account. Refused, naming the holder, when
    /// another account already signs in with it.
    pub fn link(&self, user: &str, identity: &Identity) -> Result<(), RpcError> {
        self.tx(|conn| match holder(conn, identity)? {
            Some(owner) if owner == user => Ok(()),
            Some(owner) => {
                let login = user_row(conn, &owner)?.map(|u| u.login).unwrap_or_default();
                Err(RpcError::conflict(format!(
                    "that {} account already signs in to @{login}",
                    identity.provider
                )))
            }
            None => {
                conn.execute(
                    "INSERT INTO identities (provider, subject, user_id) VALUES (?1, ?2, ?3)",
                    (&identity.provider, &identity.subject, user),
                )?;
                Ok(())
            }
        })
    }

    /// The account that signs in with `identity`, if any.
    pub fn holder_of(&self, identity: &Identity) -> Result<Option<String>, RpcError> {
        self.tx(|conn| holder(conn, identity))
    }

    /// The providers an account signs in with, in name order.
    pub fn providers_of(&self, user: &str) -> Result<Vec<String>, RpcError> {
        self.tx(|conn| {
            let mut stmt = conn
                .prepare("SELECT provider FROM identities WHERE user_id = ?1 ORDER BY provider")?;
            let rows = stmt.query_map([user], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    pub fn user(&self, id: &str) -> Result<Option<User>, RpcError> {
        self.tx(|conn| user_row(conn, id))
    }

    /// Start a browser session; returns the cookie's value.
    pub fn start_web_session(&self, user: &str) -> Result<String, RpcError> {
        let value = new_secret();
        self.tx(|conn| {
            conn.execute(
                "INSERT INTO web_sessions (id_hash, user_id, expires_ms) VALUES (?1, ?2, ?3)",
                (hash_of(&value), user, self.now() + WEB_SESSION_MS),
            )?;
            Ok(())
        })?;
        Ok(value)
    }

    /// Who a browser session belongs to, while it lasts.
    pub fn web_session_user(&self, value: &str) -> Result<Option<User>, RpcError> {
        self.tx(|conn| {
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT user_id, expires_ms FROM web_sessions WHERE id_hash = ?1",
                    [hash_of(value)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match row {
                Some((user, expires)) if expires > self.now() => user_row(conn, &user),
                _ => Ok(None),
            }
        })
    }

    pub fn end_web_session(&self, value: &str) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute(
                "DELETE FROM web_sessions WHERE id_hash = ?1",
                [hash_of(value)],
            )?;
            Ok(())
        })
    }
}
