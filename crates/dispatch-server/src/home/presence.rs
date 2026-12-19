//! Who is connected, decided from when each device was last heard from.
//!
//! The server sees silence for itself: a device that stops sending (its core
//! polls every second) for longer than the limit is silent. Each device is
//! reported silent once, and connected again once when it next speaks.
//! It also keeps which devices said their Overseer is willing to lead, and
//! with which proved key device, so the lead can be chosen among them.

use std::collections::{BTreeMap, HashMap};

/// How long a device may be quiet before it is silent: the spec's two
/// minutes.
pub const SILENCE_MS: i64 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    last_ms: i64,
    silent: bool,
}

/// Each device's last word, by account device row.
#[derive(Debug, Default)]
pub struct Presence {
    seen: HashMap<i64, Seen>,
    /// Devices whose Overseer is willing, with the key device each proved.
    willing: HashMap<i64, String>,
}

impl Presence {
    /// A device spoke at `now`. True when it was unknown or silent: it has
    /// just (re)connected.
    pub fn touch(&mut self, row: i64, now: i64) -> bool {
        let fresh = self.seen.get(&row).is_none_or(|s| s.silent);
        self.seen.insert(
            row,
            Seen {
                last_ms: now,
                silent: false,
            },
        );
        fresh
    }

    /// Devices quiet for more than `limit` at `now` that were not yet
    /// reported, with when each was last heard; they are now reported.
    pub fn newly_silent(&mut self, now: i64, limit: i64) -> Vec<(i64, i64)> {
        let mut out: Vec<(i64, i64)> = self
            .seen
            .iter_mut()
            .filter(|(_, s)| !s.silent && now - s.last_ms > limit)
            .map(|(row, s)| {
                s.silent = true;
                (*row, s.last_ms)
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// The devices heard from and not silent.
    pub fn connected(&self) -> Vec<i64> {
        self.seen
            .iter()
            .filter(|(_, s)| !s.silent)
            .map(|(row, _)| *row)
            .collect()
    }

    /// Forget a device that was signed out.
    pub fn forget(&mut self, row: i64) {
        self.seen.remove(&row);
        self.willing.remove(&row);
    }

    /// Note whether the device in `row`, holding key device `key`, is
    /// willing to lead.
    pub fn set_willing(&mut self, row: i64, key: &str, willing: bool) {
        if willing {
            self.willing.insert(row, key.to_owned());
        } else {
            self.willing.remove(&row);
        }
    }

    /// The devices that may lead now: connected and willing, each with its
    /// key device.
    pub fn eligible(&self) -> BTreeMap<i64, String> {
        self.willing
            .iter()
            .filter(|(row, _)| self.seen.get(row).is_some_and(|s| !s.silent))
            .map(|(row, key)| (*row, key.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_goes_quiet_is_silent_once_within_two_minutes() {
        let mut p = Presence::default();
        assert!(p.touch(7, 0), "first word: connected");
        assert!(!p.touch(7, 1_000));
        assert_eq!(p.newly_silent(1_000 + SILENCE_MS, SILENCE_MS), []);
        assert_eq!(p.newly_silent(1_001 + SILENCE_MS, SILENCE_MS), [(7, 1_000)]);
        assert!(
            p.newly_silent(9_000_000, SILENCE_MS).is_empty(),
            "reported once"
        );
        assert!(p.touch(7, 9_000_000), "back again");
        p.forget(7);
        assert_eq!(p.newly_silent(99_000_000, SILENCE_MS), []);
    }

    #[test]
    fn only_a_connected_willing_device_may_lead() {
        let mut p = Presence::default();
        p.touch(1, 0);
        p.touch(2, 0);
        p.set_willing(1, "k1", true);
        p.set_willing(2, "k2", false);
        assert_eq!(p.eligible(), BTreeMap::from([(1, "k1".to_owned())]));
        p.newly_silent(SILENCE_MS + 1, SILENCE_MS);
        assert!(p.eligible().is_empty(), "silent");
        p.touch(1, SILENCE_MS + 2);
        assert_eq!(p.eligible().len(), 1, "back, still willing");
        p.forget(1);
        assert!(p.eligible().is_empty(), "signed out");
    }
}
