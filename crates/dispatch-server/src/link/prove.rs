//! Proving which key device a connection holds.
//!
//! The server binds a key device (an Ed25519 key on the team's signed list)
//! to the account device whose connection holds it, so removing a member
//! names the right key devices. A signed change cannot show that: any
//! member can relay one. So the connection asks for a challenge
//! (`link.challenge`), signs it with the key device, and answers
//! (`link.prove`). The signed bytes name the nonce, this connection's
//! account device and its team, so a proof made for one connection is
//! worthless on another; the nonce works once and for five minutes.

use kernel::rpc::{ErrorKind, RpcError};
use serde::Deserialize;
use serde_json::{Value, json};

/// How long a challenge may be answered.
pub const CHALLENGE_MS: i64 = 300_000;

/// What the key device signs.
pub fn message(nonce: &str, account_device: &str, team: &str) -> Vec<u8> {
    keys::message(
        "dispatch-server/prove-device/v1",
        &[nonce.as_bytes(), account_device.as_bytes(), team.as_bytes()],
    )
}

/// A challenge waiting for its answer.
#[derive(Debug, Clone)]
pub struct Challenge {
    pub nonce: String,
    pub expires_ms: i64,
}

impl Challenge {
    pub fn new(now: i64) -> Challenge {
        Challenge {
            nonce: kernel::random_hex(32),
            expires_ms: now + CHALLENGE_MS,
        }
    }

    pub fn to_value(&self, account_device: &str, team: &str) -> Value {
        json!({
            "nonce": self.nonce,
            "accountDevice": account_device,
            "team": team,
            "expiresMs": self.expires_ms,
        })
    }
}

/// `link.prove`'s params.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Proof {
    /// The key device's id.
    pub device: String,
    /// Its signature over [`message`].
    pub sig: String,
}

/// The challenge to check a proof against: the connection's own, unused and
/// unexpired. It is spent whatever the proof turns out to be.
pub fn spend(slot: &mut Option<Challenge>, now: i64) -> Result<Challenge, RpcError> {
    match slot.take() {
        Some(c) if c.expires_ms >= now => Ok(c),
        _ => Err(RpcError::new(
            ErrorKind::Forbidden,
            "no open challenge on this connection; call `link.challenge` first",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_challenge_works_once_and_not_after_it_expires() {
        let mut slot = Some(Challenge::new(0));
        assert!(spend(&mut slot, CHALLENGE_MS).is_ok());
        assert!(spend(&mut slot, 0).is_err(), "spent");
        let mut slot = Some(Challenge::new(0));
        assert!(spend(&mut slot, CHALLENGE_MS + 1).is_err(), "expired");
        assert_ne!(
            message("n", "dev_a", "team_1"),
            message("n", "dev_b", "team_1")
        );
    }
}
