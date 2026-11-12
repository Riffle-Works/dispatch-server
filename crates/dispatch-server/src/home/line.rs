//! The team's clear line: facts the server itself saw, written in the clear
//! with a number and a time, such as "this device went silent". Cores read
//! it with `line.hello` and turn it into stalled sessions and released
//! claims; it holds no team content.
//!
//! It is a log of its own (`line.db`), not part of a sealed project's log,
//! because today's cores open every entry of a project's log as sealed; see
//! `docs/core-changes.md`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use kernel::methods::{Access, MethodTable, method};
use kernel::rpc::RpcError;
use schemars::JsonSchema;
use sequence::Sequencer;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Parts;
use super::store::{Blind, Reply};

/// One fact for the line.
#[derive(Debug, Clone, PartialEq)]
pub enum Fact {
    /// A device spoke after being silent or unknown.
    Connected { account: String, keys: Vec<String> },
    /// A device has been quiet longer than the silence limit.
    Silent {
        account: String,
        keys: Vec<String>,
        last_ms: i64,
    },
    /// A member was removed: these devices are no longer served, and the
    /// team's devices should start a new key epoch without them.
    MemberRemoved { user: String, keys: Vec<String> },
    /// One device was signed out.
    DeviceRevoked { account: String, keys: Vec<String> },
    /// The key device whose core should lead the team now (none when no
    /// connected device is willing), replacing `previous`. Advice: only the
    /// named core writes the lead into the team's sealed projects.
    LeadNamed {
        device: Option<String>,
        previous: Option<String>,
    },
}

impl Fact {
    /// The fact as written to the line, naming the key team it is about
    /// (the id cores know the team by), or none before one is founded.
    fn to_value(&self, keys_team: Option<&str>) -> Value {
        let mut value = self.body();
        value["team"] = keys_team.map_or(Value::Null, Value::from);
        value
    }

    fn body(&self) -> Value {
        match self {
            Fact::Connected { account, keys } => {
                json!({ "kind": "device.connected", "accountDevice": account, "devices": keys })
            }
            Fact::Silent {
                account,
                keys,
                last_ms,
            } => json!({ "kind": "device.silent", "accountDevice": account, "devices": keys,
                          "lastSeenMs": last_ms }),
            Fact::MemberRemoved { user, keys } => {
                json!({ "kind": "member.removed", "user": user, "devices": keys })
            }
            Fact::DeviceRevoked { account, keys } => {
                json!({ "kind": "device.revoked", "accountDevice": account, "devices": keys })
            }
            Fact::LeadNamed { device, previous } => {
                json!({ "kind": "lead.named", "device": device, "previous": previous })
            }
        }
    }
}

/// The line's log.
#[derive(Debug)]
pub struct Line {
    log: Mutex<Sequencer<Blind>>,
}

impl Line {
    pub fn open(path: &Path) -> Result<Line, RpcError> {
        Ok(Line {
            log: Mutex::new(Sequencer::open(path)?),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Sequencer<Blind>> {
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Write a fact at `at_ms`; returns its number.
    pub fn add(&self, fact: &Fact, keys_team: Option<&str>, at_ms: i64) -> Result<u64, RpcError> {
        let mut log = self.lock();
        let cid = format!("fact-{}", kernel::random_hex(8));
        log.submit(&cid, "server", at_ms, &fact.to_value(keys_team))?;
        Ok(log.last())
    }

    /// Entries after `after`, at most `limit`.
    pub fn after(&self, after: u64, limit: u32) -> Result<Vec<sequence::Entry>, RpcError> {
        self.lock().entries_after(after, limit)
    }

    /// The device the line last named to lead, if any.
    pub fn last_lead(&self) -> Result<Option<String>, RpcError> {
        let log = self.lock();
        let (mut after, mut lead) = (0, None);
        loop {
            let entries = log.entries_after(after, 2000)?;
            let Some(last) = entries.last() else {
                return Ok(lead);
            };
            after = last.n;
            for e in &entries {
                if e.command["kind"] == "lead.named" {
                    lead = e.command["device"].as_str().map(str::to_owned);
                }
            }
        }
    }

    /// Restore an entry exported elsewhere, at its own number.
    pub fn restore(&self, entry: &sequence::Entry) -> Result<(), RpcError> {
        self.lock().append(entry).map(|_| ())
    }
}

impl Parts {
    /// Write a fact and tell connected devices it is there.
    pub fn fact(&self, fact: &Fact) -> Result<u64, RpcError> {
        let n = self
            .line
            .add(fact, self.keys_team()?.as_deref(), self.clock.now())?;
        self.notify("line.added", &json!({ "n": n }));
        Ok(n)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HelloParams {
    after: u64,
}

pub fn register(table: &mut MethodTable, parts: &Arc<Parts>) {
    let p = parts.clone();
    table.add(
        method(
            "line.hello",
            "The facts the server wrote in the clear after `after`.",
            move |_, params: HelloParams| {
                let entries = p.line.after(params.after, 2000)?;
                Ok(Reply::entries(
                    entries
                        .iter()
                        .map(|e| serde_json::to_value(e).unwrap_or_default())
                        .collect(),
                ))
            },
        )
        .access(Access::Session),
    );
}
