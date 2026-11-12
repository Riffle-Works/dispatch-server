//! Stripe's webhooks: checking their signature and reading what changed.
//!
//! The `Stripe-Signature` header is `t=<unix seconds>,v1=<hex>`, where the
//! hex is HMAC-SHA256 of `<t>.<raw body>` under the endpoint's signing
//! secret. A signature older than five minutes is refused, so a captured
//! request cannot be replayed later.
//! Docs: <https://docs.stripe.com/webhooks#verify-manually>.

use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;

use super::record::Change;

/// How old a signed webhook may be, in seconds.
pub const TOLERANCE_S: i64 = 300;

/// The `v1` signature of `body` at `t` under `secret`, as hex.
pub fn sign(secret: &str, t: i64, body: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(t.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    mac.finalize()
        .into_bytes()
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Check a webhook's signature header at `now_s`; the event when it holds.
pub fn verify(secret: &str, header: &str, body: &[u8], now_s: i64) -> Result<Value, String> {
    let mut t = None;
    let mut sigs = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => t = v.parse::<i64>().ok(),
            Some(("v1", v)) => sigs.push(v.to_owned()),
            _ => {}
        }
    }
    let t = t.ok_or("no timestamp")?;
    if (now_s - t).abs() > TOLERANCE_S {
        return Err("the signature is too old".into());
    }
    let expected = sign(secret, t, body);
    // Compare without stopping at the first difference.
    let matches = sigs.iter().any(|s| {
        s.len() == expected.len()
            && s.bytes()
                .zip(expected.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    });
    if !matches {
        return Err("the signature does not match".into());
    }
    serde_json::from_slice(body).map_err(|_| "the body is not JSON".to_owned())
}

/// What an event changes, if it is one the server follows. The team is in
/// the subscription's metadata (set at checkout) or the checkout's
/// `client_reference_id`.
pub fn change(event: &Value) -> Option<Change> {
    let object = &event["data"]["object"];
    let text = |v: &Value| v.as_str().map(str::to_owned);
    match event["type"].as_str()? {
        "checkout.session.completed" => Some(Change::Customer {
            team: text(&object["client_reference_id"])?,
            customer: text(&object["customer"])?,
        }),
        "customer.subscription.created" | "customer.subscription.updated" => {
            let item = &object["items"]["data"][0];
            Some(Change::Subscription {
                team: text(&object["metadata"]["team"])?,
                subscription: text(&object["id"])?,
                item: text(&item["id"])?,
                seats: u32::try_from(item["quantity"].as_u64()?).ok()?,
                status: text(&object["status"])?,
            })
        }
        "customer.subscription.deleted" => Some(Change::Ended {
            team: text(&object["metadata"]["team"])?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_signed_webhook_verifies_and_a_forged_or_old_one_does_not() {
        let body = br#"{"type":"customer.subscription.deleted","data":{"object":{"metadata":{"team":"team_1"}}}}"#;
        let sig = sign("whsec_x", 1_000, body);
        // HMAC-SHA256 of `1000.<body>`, as Python's hmac module computes it.
        assert_eq!(
            sig,
            "de6d6539451216ba12781b17e33c35336e006b1b249426b59d0d067f0878c431"
        );
        let header = format!("t=1000,v1={sig}");
        let event = verify("whsec_x", &header, body, 1_100).unwrap();
        assert_eq!(
            change(&event),
            Some(Change::Ended {
                team: "team_1".into()
            })
        );
        assert!(verify("whsec_y", &header, body, 1_100).is_err());
        assert!(verify("whsec_x", &header, b"{}", 1_100).is_err());
        assert!(verify("whsec_x", &header, body, 1_000 + TOLERANCE_S + 1).is_err());
        assert!(verify("whsec_x", "v1=abc", body, 1_000).is_err());
    }

    #[test]
    fn subscription_events_name_the_team_and_seats() {
        let event = json!({ "type": "customer.subscription.updated", "data": { "object": {
            "id": "sub_1", "status": "active", "metadata": { "team": "team_1" },
            "items": { "data": [{ "id": "si_1", "quantity": 4 }] } } } });
        assert_eq!(
            change(&event),
            Some(Change::Subscription {
                team: "team_1".into(),
                subscription: "sub_1".into(),
                item: "si_1".into(),
                seats: 4,
                status: "active".into(),
            })
        );
        assert_eq!(change(&json!({ "type": "invoice.paid" })), None);
    }
}
