//! Naming each team's lead: the one core whose Overseer acts for everyone.
//!
//! The server cannot write into a team's sealed projects, so it only
//! advises. Each core says whether its Overseer is willing
//! (`presence.willing`), held against the key device its connection
//! proved. The server picks one connected, willing device by the team's
//! order of preference (set by an admin; earliest signed in otherwise) and
//! writes `lead.named` in the clear line whenever the choice changes,
//! including when the lead goes silent. The named core writes itself in as
//! lead; the line's rules decide.

use std::collections::BTreeMap;

use kernel::rpc::RpcError;

use crate::app::App;
use crate::home::{Fact, Home};

/// The key device to lead: the first device in `preference` (account
/// device rows, best first) that may lead now.
pub fn choose(preference: &[i64], eligible: &BTreeMap<i64, String>) -> Option<String> {
    preference.iter().find_map(|row| eligible.get(row)).cloned()
}

/// Choose the team's lead again and, when it changed, say so in the line.
pub fn review(app: &App, home: &Home) -> Result<(), RpcError> {
    if home.parts.keys_team()?.is_none() {
        return Ok(());
    }
    let preference = app.accounts.lead_preference(&home.parts.team)?;
    let mut lead = home
        .parts
        .lead
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut eligible = home
        .parts
        .presence
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .eligible();
    // Willingness was given by a key device that proved itself; one removed
    // from the team since then may not be named.
    let listed = home.on_roster(eligible.values().cloned())?;
    eligible.retain(|_, key| listed.contains(key));
    let chosen = choose(&preference, &eligible);
    if chosen == *lead {
        return Ok(());
    }
    home.parts.fact(&Fact::LeadNamed {
        device: chosen.clone(),
        previous: lead.clone(),
    })?;
    *lead = chosen;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_willing_connected_device_in_order_leads() {
        let eligible = BTreeMap::from([(2, "k2".to_owned()), (3, "k3".to_owned())]);
        assert_eq!(choose(&[1, 2, 3], &eligible), Some("k2".into()));
        assert_eq!(choose(&[3, 2], &eligible), Some("k3".into()), "by order");
        assert_eq!(choose(&[1], &eligible), None, "none may lead");
    }
}
