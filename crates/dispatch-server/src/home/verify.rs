//! Checking who sent a sealed value without opening it.
//!
//! A sealed value names its sender in its clear header and carries the
//! sender's signature over the header, nonce and ciphertext. The server
//! cannot open it, but it can check that signature against the sender's key
//! on the team's verified device list: a device not on the list, or anyone
//! naming a member's id, is refused before anything is stored. The signed
//! bytes are built exactly as `keys::seal` builds them (its helpers are
//! private; `docs/core-changes.md` asks for a public `verify_sender`).

use kernel::rpc::{ErrorKind, RpcError};
use keys::device::DevicePub;
use keys::roster;
use keys::seal::Sealed;
use rusqlite::Connection;

use super::store::chain;

fn forbidden(message: &str) -> RpcError {
    RpcError::new(ErrorKind::Forbidden, message)
}

/// The bytes a sealed value's sender signed.
fn signed_part(sealed: &Sealed) -> Result<Vec<u8>, RpcError> {
    let h = &sealed.header;
    let aad = keys::message(
        "dispatch/change/v1",
        &[
            h.team.as_bytes(),
            h.project.as_bytes(),
            h.device.as_bytes(),
            &h.epoch.to_be_bytes(),
            h.outer.as_bytes(),
        ],
    );
    let nonce = keys::unb64(&sealed.nonce).map_err(|_| forbidden("an unreadable nonce"))?;
    let ct = keys::unb64(&sealed.ct).map_err(|_| forbidden("an unreadable ciphertext"))?;
    Ok(keys::message(
        "dispatch/change-sig/v1",
        &[&aad, &nonce, &ct],
    ))
}

/// Check that `sender` signed `sealed`.
pub fn signed_by(sealed: &Sealed, sender: &DevicePub) -> Result<(), RpcError> {
    if sender.id != sealed.header.device {
        return Err(forbidden("the value names another sender"));
    }
    sender
        .verify(&signed_part(sealed)?, &sealed.sig)
        .map_err(|_| forbidden("the sender's signature does not verify"))
}

/// Check that `sealed` was signed by a device on `team`'s current device
/// list, as the home stores it.
pub fn member_signed(conn: &Connection, team: &str, sealed: &Sealed) -> Result<(), RpcError> {
    let list = roster::verify(&chain(conn, team)?)
        .map_err(|e| RpcError::internal(format!("the stored device list: {e}")))?;
    let sender = list
        .device(&sealed.header.device)
        .ok_or_else(|| forbidden("that device is not on the team's device list"))?;
    signed_by(sealed, sender)
}

#[cfg(test)]
mod tests {
    use keys::device::DeviceKeys;
    use keys::seal::{Header, TeamKey, seal};

    use super::*;

    #[test]
    fn only_the_named_senders_signature_verifies() {
        let alice = DeviceKeys::generate();
        let mallory = DeviceKeys::generate();
        let key = TeamKey::generate();
        let header = |device: &DeviceKeys| Header {
            team: "tm-a".into(),
            project: "s-p".into(),
            device: device.id(),
            epoch: 0,
            outer: "o".into(),
        };
        let real = seal(&key, header(&alice), b"x", &alice).unwrap();
        signed_by(&real, &alice.public("a")).unwrap();

        // Mallory names Alice as the sender but can only sign as herself.
        let mut forged = seal(&key, header(&mallory), b"x", &mallory).unwrap();
        forged.header.device = alice.id();
        assert!(signed_by(&forged, &alice.public("a")).is_err());
        let mut tampered = real.clone();
        tampered.header.outer = "other".into();
        assert!(signed_by(&tampered, &alice.public("a")).is_err());
        assert!(signed_by(&real, &mallory.public("m")).is_err());
    }
}
