//! How a team stands: a pure decision from its member count, its paid seats
//! and its payment status.

use serde::Serialize;

use super::Record;

/// Grace before a team past its seats, or whose payment stopped, is paused.
pub const GRACE_MS: i64 = 14 * 86_400_000;

/// A team's standing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Standing {
    /// This server has no billing: no seat limit.
    SelfHosted,
    /// Within its seats and paid up.
    #[serde(rename_all = "camelCase")]
    Ok { members: u32, seats: u32 },
    /// Told, not yet paused: more members than seats, or a payment failed.
    #[serde(rename_all = "camelCase")]
    Notice {
        members: u32,
        seats: u32,
        why: String,
        paused_from_ms: i64,
    },
    /// Past the grace: reads and exports work, new content waits for payment.
    #[serde(rename_all = "camelCase")]
    Paused {
        members: u32,
        seats: u32,
        why: String,
    },
}

impl Standing {
    /// Whether cores may add content.
    pub fn may_write(&self) -> bool {
        !matches!(self, Standing::Paused { .. })
    }
}

/// The seats a subscription is charged for. A team no bigger than the free
/// size pays for none; a bigger one pays for every member.
pub fn billed_seats(members: u32, free_seats: u32) -> u32 {
    if members <= free_seats { 0 } else { members }
}

/// Decide a team's standing at `now`. `over_since_ms` is when the team was
/// first seen past its seats (the caller records it).
pub fn standing(
    billing: bool,
    members: u32,
    free_seats: u32,
    record: &Record,
    over_since_ms: Option<i64>,
    now: i64,
) -> Standing {
    if !billing {
        return Standing::SelfHosted;
    }
    let paying = matches!(record.status.as_str(), "active" | "trialing" | "past_due");
    let seats = free_seats.max(if paying { record.paid_seats } else { 0 });
    let late = (record.status == "past_due")
        .then_some(record.status_since_ms)
        .flatten();
    let over = (members > seats).then_some(over_since_ms.unwrap_or(now));
    let (why, since) = match (late, over) {
        (Some(since), _) => ("a payment failed".to_owned(), since),
        (None, Some(since)) => (format!("{members} members and {seats} paid seats"), since),
        (None, None) => return Standing::Ok { members, seats },
    };
    if now - since > GRACE_MS {
        Standing::Paused {
            members,
            seats,
            why,
        }
    } else {
        Standing::Notice {
            members,
            seats,
            why,
            paused_from_ms: since + GRACE_MS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paid(seats: u32, status: &str, since: i64) -> Record {
        Record {
            paid_seats: seats,
            status: status.into(),
            status_since_ms: Some(since),
            ..Record::default()
        }
    }

    #[test]
    fn a_team_within_the_free_size_pays_for_none_and_a_bigger_one_for_all() {
        assert_eq!(billed_seats(1, 3), 0);
        assert_eq!(billed_seats(3, 3), 0);
        assert_eq!(billed_seats(4, 3), 4);
        // With no free seats, everyone is paid for.
        assert_eq!(billed_seats(1, 0), 1);
    }

    #[test]
    fn a_team_past_its_seats_is_told_then_paused_never_deleted() {
        let none = Record::default();
        assert_eq!(standing(false, 99, 0, &none, None, 0), Standing::SelfHosted);
        assert_eq!(
            standing(true, 2, 3, &none, None, 0),
            Standing::Ok {
                members: 2,
                seats: 3
            }
        );
        let told = standing(true, 4, 3, &none, Some(0), 1);
        assert!(
            matches!(told, Standing::Notice { paused_from_ms, .. } if paused_from_ms == GRACE_MS)
        );
        assert!(told.may_write());
        let paused = standing(true, 4, 3, &none, Some(0), GRACE_MS + 1);
        assert!(!paused.may_write());
        // Paying for the seats ends it.
        assert_eq!(
            standing(true, 4, 0, &paid(4, "active", 0), Some(0), GRACE_MS + 1),
            Standing::Ok {
                members: 4,
                seats: 4
            }
        );
        // A failed payment is a notice, then a pause; a canceled
        // subscription pays for nothing.
        assert!(standing(true, 1, 0, &paid(1, "past_due", 0), None, 1).may_write());
        assert!(!standing(true, 1, 0, &paid(1, "past_due", 0), None, GRACE_MS + 1).may_write());
        assert!(matches!(
            standing(true, 1, 0, &paid(5, "canceled", 0), None, 1),
            Standing::Notice { seats: 0, .. }
        ));
    }
}
