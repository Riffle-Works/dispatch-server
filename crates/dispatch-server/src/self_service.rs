//! A person acting on their own account across the account database and
//! the teams' homes: leaving a team, deleting the account, and downloading
//! what the server holds about them.

use std::collections::BTreeSet;

use kernel::rpc::RpcError;
use serde_json::{Value, json};

use crate::app::App;
use crate::home::Fact;

/// Facts on a team's line that are about one person: their devices'
/// connections and sign-outs, and their removal. Lead facts are about the
/// team, so they are left out.
fn about(command: &Value, user: &str, devices: &BTreeSet<String>) -> bool {
    match command["kind"].as_str() {
        Some("device.connected" | "device.silent" | "device.revoked") => command["accountDevice"]
            .as_str()
            .is_some_and(|d| devices.contains(d)),
        Some("member.removed") => command["user"] == user,
        _ => false,
    }
}

impl App {
    /// `user` leaves `team`: their devices there are cut off and the line
    /// says they were removed, exactly as when an admin removes them.
    pub fn leave_team(&self, team: &str, user: &str) -> Result<(), RpcError> {
        let rows = self.accounts.leave_team(team, user)?;
        self.signed_out(team, &rows, |keys| Fact::MemberRemoved {
            user: user.to_owned(),
            keys,
        });
        Ok(())
    }

    /// Delete `user`'s account. Returns the teams they left, whose seats
    /// the caller brings down.
    pub fn delete_account(&self, user: &str) -> Result<Vec<String>, RpcError> {
        let left = self.accounts.delete_account(user)?;
        for (team, rows) in &left {
            self.signed_out(team, rows, |keys| Fact::MemberRemoved {
                user: user.to_owned(),
                keys,
            });
        }
        Ok(left.into_iter().map(|(team, _)| team).collect())
    }

    /// What the server holds about `user`, as one JSON document: their
    /// account rows and, from each team their devices were on, the clear
    /// facts about those devices and about them. Nothing sealed, nothing
    /// about anyone else, and no secret.
    pub fn account_export(&self, user: &str) -> Result<Value, RpcError> {
        let mut data = self.accounts.account_data(user)?;
        let devices: BTreeSet<String> = data["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d["id"].as_str().map(str::to_owned))
            .collect();
        let teams: BTreeSet<String> = data["teams"]
            .as_array()
            .into_iter()
            .chain(data["devices"].as_array())
            .flatten()
            .filter_map(|t| t.get("team").or_else(|| t.get("id")))
            .filter_map(|t| t.as_str().map(str::to_owned))
            .collect();
        let mut facts = Vec::new();
        for team in teams {
            if !self.homes.root().join(&team).exists() {
                continue;
            }
            let home = self.homes.get(&team)?;
            let mut after = 0;
            loop {
                let entries = home.parts.line.after(after, 2000)?;
                let Some(last) = entries.last() else {
                    break;
                };
                after = last.n;
                facts.extend(
                    entries
                        .iter()
                        .filter(|e| about(&e.command, user, &devices))
                        .map(|e| json!({ "team": team, "atMs": e.at_ms, "fact": e.command })),
                );
            }
        }
        data["connectionFacts"] = Value::Array(facts);
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_facts_about_the_person_are_theirs() {
        let mine: BTreeSet<String> = ["dev_a".to_owned()].into();
        let fact = |v: Value| about(&v, "usr_a", &mine);
        assert!(fact(
            json!({ "kind": "device.silent", "accountDevice": "dev_a" })
        ));
        assert!(!fact(
            json!({ "kind": "device.silent", "accountDevice": "dev_b" })
        ));
        assert!(fact(json!({ "kind": "member.removed", "user": "usr_a" })));
        assert!(!fact(json!({ "kind": "member.removed", "user": "usr_b" })));
        assert!(!fact(json!({ "kind": "lead.named", "device": "dev_a" })));
    }
}
