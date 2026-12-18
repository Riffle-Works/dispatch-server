//! Accounts: people, the ways they sign in, teams and their members, invites,
//! device sign-in and each team's billing record. One database,
//! `accounts.db`, holds them; no team content is ever in it.
//!
//! Every secret handed out (a browser session, an invite, a device code or
//! token) is stored only as its SHA-256.

#[cfg(test)]
mod device_invite_tests;
mod device_invites;
mod devices;
mod lead;
mod self_service;
mod teams;
#[cfg(test)]
mod tests;
mod users;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use base64::Engine;
use kernel::rpc::RpcError;
use kernel::store::{Migration, Store};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::clock::Clock;

pub use device_invites::CodeInvite;
pub use devices::{Claim, Device, DeviceCode};
pub use teams::{Member, Role, Team};
pub use users::{Identity, User, handle_of};

const MIGRATIONS: &[Migration] = &[Migration {
    id: "accounts/0001",
    sql: "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
          CREATE TABLE users (id TEXT PRIMARY KEY, login TEXT NOT NULL UNIQUE, name TEXT,
                              created_ms INTEGER NOT NULL);
          CREATE TABLE identities (provider TEXT NOT NULL, subject TEXT NOT NULL,
                                   user_id TEXT NOT NULL, PRIMARY KEY (provider, subject));
          CREATE TABLE web_sessions (id_hash TEXT PRIMARY KEY, user_id TEXT NOT NULL,
                                     expires_ms INTEGER NOT NULL);
          CREATE TABLE teams (id TEXT PRIMARY KEY, name TEXT NOT NULL, created_by TEXT NOT NULL,
                              created_ms INTEGER NOT NULL);
          CREATE TABLE members (team_id TEXT NOT NULL, user_id TEXT NOT NULL, role TEXT NOT NULL,
                                joined_ms INTEGER NOT NULL, PRIMARY KEY (team_id, user_id));
          CREATE TABLE invites (token_hash TEXT PRIMARY KEY, team_id TEXT NOT NULL,
                                role TEXT NOT NULL, created_by TEXT NOT NULL,
                                expires_ms INTEGER NOT NULL, used_by TEXT);
          CREATE TABLE device_codes (device_hash TEXT PRIMARY KEY, user_code TEXT NOT NULL UNIQUE,
                                     client TEXT NOT NULL, expires_ms INTEGER NOT NULL,
                                     user_id TEXT, team_id TEXT,
                                     denied INTEGER NOT NULL DEFAULT 0,
                                     claimed INTEGER NOT NULL DEFAULT 0);
          CREATE TABLE devices (row INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE,
                                token_hash TEXT NOT NULL UNIQUE, user_id TEXT NOT NULL,
                                team_id TEXT NOT NULL, client TEXT NOT NULL,
                                created_ms INTEGER NOT NULL, last_seen_ms INTEGER,
                                revoked INTEGER NOT NULL DEFAULT 0);",
}];

/// The account database.
#[derive(Debug)]
pub struct Accounts {
    store: Mutex<Store>,
    clock: Clock,
}

impl Accounts {
    /// Open (creating if needed) `accounts.db` in `dir`.
    pub fn open(dir: &Path, clock: Clock) -> Result<Accounts, RpcError> {
        std::fs::create_dir_all(dir).map_err(|e| RpcError::internal(e.to_string()))?;
        let mut store = Store::open(&dir.join("accounts.db"), &all_migrations())?;
        // A deleted account's rows are overwritten, not left in free pages.
        store
            .conn_mut()
            .pragma_update(None, "secure_delete", "ON")?;
        Ok(Accounts {
            store: Mutex::new(store),
            clock,
        })
    }

    /// An in-memory database, for tests.
    pub fn in_memory(clock: Clock) -> Result<Accounts, RpcError> {
        Ok(Accounts {
            store: Mutex::new(Store::open_in_memory(&all_migrations())?),
            clock,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Run `f` in one transaction.
    pub(crate) fn tx<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, RpcError>,
    ) -> Result<T, RpcError> {
        let mut store = self.lock();
        let tx = store.conn_mut().transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub(crate) fn now(&self) -> i64 {
        self.clock.now()
    }

    /// This server's id: made once, and what `machine.whoami` answers, so a
    /// core's invite link names the server as the team's home.
    pub fn server_id(&self) -> Result<String, RpcError> {
        self.tx(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO meta (key, value) VALUES ('server_id', ?1)",
                [new_id("srv")],
            )?;
            Ok(
                conn.query_row("SELECT value FROM meta WHERE key = 'server_id'", [], |r| {
                    r.get(0)
                })?,
            )
        })
    }
}

fn all_migrations() -> Vec<Migration> {
    MIGRATIONS
        .iter()
        .chain(crate::billing::MIGRATIONS)
        .chain(lead::MIGRATIONS)
        .chain(device_invites::MIGRATIONS)
        .copied()
        .collect()
}

/// The SHA-256 of a secret, as stored.
pub fn hash_of(secret: &str) -> String {
    use std::fmt::Write as _;
    Sha256::digest(secret.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// 32 random bytes, URL-safe: a secret to hand out once.
pub fn new_secret() -> String {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).expect("the OS has randomness");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// An id that cannot be guessed, such as `team_1f2e…`.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", kernel::random_hex(9))
}
