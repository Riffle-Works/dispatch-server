//! Device sign-in (the OAuth device flow of RFC 8628, without OAuth): a core
//! asks for a code, its person approves the code on the website for one of
//! their teams, and the core collects a device token bound to that team.

use kernel::rpc::RpcError;
use rusqlite::OptionalExtension;

use super::{Accounts, hash_of, new_id, new_secret};

/// How long a code waits for its person.
const CODE_MS: i64 = 15 * 60_000;
/// No vowels and no easily confused letters: a code never spells a word.
const ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// What a core is told when it asks to sign in.
#[derive(Debug, Clone)]
pub struct DeviceCode {
    /// The core's secret for collecting its token. Never shown to a person.
    pub device_code: String,
    /// What the person types on the website, such as `BCDF-GHJK`.
    pub user_code: String,
    pub expires_in_s: i64,
}

/// A device signed in to a team.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Its row: the number the link knows it by.
    pub row: i64,
    pub id: String,
    pub user: String,
    pub team: String,
    /// What the core called itself when it asked, such as `laptop`.
    pub client: String,
    pub last_seen_ms: Option<i64>,
}

/// The answer to a core collecting its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    Pending,
    Denied,
    Expired,
    /// Approved: the token, given once, and the device it signs in as.
    Ok {
        token: String,
        device: Device,
    },
}

/// A code as people type it: upper case, the dash optional.
pub(super) fn normal(code: &str) -> String {
    let letters: String = code
        .chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if letters.len() == 8 {
        format!("{}-{}", &letters[..4], &letters[4..])
    } else {
        letters
    }
}

fn user_code() -> String {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).expect("the OS has randomness");
    let letters: String = raw
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect();
    normal(&letters)
}

/// A code's row: client, expiry, approver, team, denied, claimed.
type CodeRow = (String, i64, Option<String>, Option<String>, bool, bool);

const DEVICE_COLUMNS: &str = "row, id, user_id, team_id, client, last_seen_ms";

fn device_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        row: r.get(0)?,
        id: r.get(1)?,
        user: r.get(2)?,
        team: r.get(3)?,
        client: r.get(4)?,
        last_seen_ms: r.get(5)?,
    })
}

impl Accounts {
    /// A core asks to sign in, calling itself `client`.
    pub fn start_device_code(&self, client: &str) -> Result<DeviceCode, RpcError> {
        let device_code = new_secret();
        let code = user_code();
        let client: String = client.chars().take(100).collect();
        self.tx(|conn| {
            conn.execute(
                "INSERT INTO device_codes (device_hash, user_code, client, expires_ms)
                 VALUES (?1, ?2, ?3, ?4)",
                (hash_of(&device_code), &code, &client, self.now() + CODE_MS),
            )?;
            Ok(())
        })?;
        Ok(DeviceCode {
            device_code,
            user_code: code,
            expires_in_s: CODE_MS / 1000,
        })
    }

    /// The name a waiting code's core gave, for the approval page.
    pub fn pending_code(&self, code: &str) -> Result<Option<String>, RpcError> {
        self.tx(|conn| {
            Ok(conn
                .query_row(
                    "SELECT client FROM device_codes WHERE user_code = ?1 AND expires_ms > ?2
                     AND user_id IS NULL AND denied = 0",
                    (normal(code), self.now()),
                    |r| r.get(0),
                )
                .optional()?)
        })
    }

    /// The signed-in person approves a code for one of their teams.
    pub fn approve_code(&self, code: &str, user: &str, team: &str) -> Result<(), RpcError> {
        if self.role(team, user)?.is_none() {
            return Err(RpcError::not_found("you are not in that team"));
        }
        if self.pending_code(code)?.is_none() {
            return Err(RpcError::not_found(
                "no device is waiting with that code; it may have expired",
            ));
        }
        self.tx(|conn| {
            conn.execute(
                "UPDATE device_codes SET user_id = ?1, team_id = ?2 WHERE user_code = ?3",
                (user, team, normal(code)),
            )?;
            Ok(())
        })
    }

    pub fn deny_code(&self, code: &str) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute(
                "UPDATE device_codes SET denied = 1 WHERE user_code = ?1",
                [normal(code)],
            )?;
            Ok(())
        })
    }

    /// The core collects its token: once, after approval.
    pub fn claim_code(&self, device_code: &str) -> Result<Claim, RpcError> {
        self.tx(|conn| {
            let row: Option<CodeRow> = conn
                .query_row(
                    "SELECT client, expires_ms, user_id, team_id, denied, claimed
                     FROM device_codes WHERE device_hash = ?1",
                    [hash_of(device_code)],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((client, expires, user, team, denied, claimed)) = row else {
                return Ok(Claim::Expired);
            };
            if claimed || expires <= self.now() {
                return Ok(Claim::Expired);
            }
            if denied {
                return Ok(Claim::Denied);
            }
            let (Some(user), Some(team)) = (user, team) else {
                return Ok(Claim::Pending);
            };
            conn.execute(
                "UPDATE device_codes SET claimed = 1 WHERE device_hash = ?1",
                [hash_of(device_code)],
            )?;
            let token = new_secret();
            let id = new_id("dev");
            conn.execute(
                "INSERT INTO devices (id, token_hash, user_id, team_id, client, created_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (&id, hash_of(&token), &user, &team, &client, self.now()),
            )?;
            let device = Device {
                row: conn.last_insert_rowid(),
                id,
                user,
                team,
                client,
                last_seen_ms: None,
            };
            Ok(Claim::Ok { token, device })
        })
    }

    /// The live device a token belongs to: not revoked, and its person still
    /// a member of its team.
    pub fn device_by_token(&self, token: &str) -> Result<Option<Device>, RpcError> {
        self.tx(|conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "SELECT {DEVICE_COLUMNS} FROM devices d WHERE token_hash = ?1 AND revoked = 0
                         AND EXISTS (SELECT 1 FROM members m WHERE m.team_id = d.team_id
                                     AND m.user_id = d.user_id)"
                    ),
                    [hash_of(token)],
                    device_of,
                )
                .optional()?)
        })
    }

    /// Whether the device in `row` may still be served.
    pub fn device_live(&self, row: i64) -> Result<bool, RpcError> {
        self.tx(|conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM devices d WHERE row = ?1 AND revoked = 0
                     AND EXISTS (SELECT 1 FROM members m WHERE m.team_id = d.team_id
                                 AND m.user_id = d.user_id)",
                    [row],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
    }

    /// Sign one device out. Only its owner or a team admin may.
    /// Returns the device's row.
    pub fn revoke_device(&self, team: &str, id: &str, by: &str) -> Result<i64, RpcError> {
        let devices = self.devices_of(team)?;
        let device = devices
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| RpcError::not_found("no such device on this team"))?;
        let admin = self.role(team, by)? == Some(super::Role::Admin);
        if device.user != by && !admin {
            return Err(RpcError::not_found("no such device of yours"));
        }
        self.tx(|conn| {
            conn.execute(
                "UPDATE devices SET revoked = 1 WHERE row = ?1",
                [device.row],
            )?;
            Ok(device.row)
        })
    }

    /// The team's signed-in devices.
    pub fn devices_of(&self, team: &str) -> Result<Vec<Device>, RpcError> {
        self.tx(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {DEVICE_COLUMNS} FROM devices WHERE team_id = ?1 AND revoked = 0
                 ORDER BY created_ms"
            ))?;
            let rows = stmt.query_map([team], device_of)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// A device by its row, signed out or not.
    pub fn device_by_row(&self, row: i64) -> Result<Option<Device>, RpcError> {
        self.tx(|conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE row = ?1"),
                    [row],
                    device_of,
                )
                .optional()?)
        })
    }

    /// Note when a device was last heard from.
    pub fn touch_device(&self, row: i64, at_ms: i64) -> Result<(), RpcError> {
        self.tx(|conn| {
            conn.execute(
                "UPDATE devices SET last_seen_ms = ?1 WHERE row = ?2",
                (at_ms, row),
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::normal;

    #[test]
    fn codes_read_however_they_are_typed() {
        assert_eq!(normal("bcdf ghjk"), "BCDF-GHJK");
        assert_eq!(normal("BCDF-GHJK"), "BCDF-GHJK");
    }
}
