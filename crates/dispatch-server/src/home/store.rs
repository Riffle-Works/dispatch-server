//! The home's tables and the helpers its methods share. The tables are
//! dispatch-core's blind home's, with one addition: which account device
//! put which device on the signed list, so removing a member can name the
//! key devices to drop.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kernel::rpc::RpcError;
use kernel::store::Migration;
use keys::roster::{self, Stored};
use rusqlite::{Connection, OptionalExtension};
use sequence::{Outcome, Rules, Sequencer, Stamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        id: "team/0001-hosted",
        sql: "CREATE TABLE hosted_teams (id TEXT PRIMARY KEY, created_ms INTEGER NOT NULL);
              CREATE TABLE hosted_roster (team TEXT NOT NULL, n INTEGER NOT NULL, stored TEXT NOT NULL,
                                          PRIMARY KEY (team, n));
              CREATE TABLE hosted_envelopes (team TEXT NOT NULL, epoch INTEGER NOT NULL, device TEXT NOT NULL,
                                             envelope TEXT NOT NULL, PRIMARY KEY (team, epoch, device));
              CREATE TABLE hosted_invites (id TEXT PRIMARY KEY, team TEXT NOT NULL, sealed TEXT NOT NULL,
                                           expires_ms INTEGER NOT NULL);
              CREATE TABLE hosted_projects (id TEXT PRIMARY KEY, team TEXT NOT NULL, created_ms INTEGER NOT NULL);
              CREATE TABLE hosted_snapshots (project TEXT PRIMARY KEY, n INTEGER NOT NULL, sealed TEXT NOT NULL,
                                             at_ms INTEGER NOT NULL);",
    },
    Migration {
        id: "server/0001-device-keys",
        sql: "CREATE TABLE device_keys (account_row INTEGER NOT NULL, keys_device TEXT NOT NULL,
                                        PRIMARY KEY (account_row, keys_device));
              CREATE TABLE run_logs (run TEXT NOT NULL, n INTEGER NOT NULL, sealed TEXT NOT NULL,
                                     at_ms INTEGER NOT NULL, PRIMARY KEY (run, n));
              CREATE INDEX run_logs_age ON run_logs (at_ms);",
    },
    // What each sealed project is (its name and repo), sealed like the rest.
    Migration {
        id: "team/0005-hosted-about",
        sql: "CREATE TABLE hosted_about (project TEXT PRIMARY KEY, sealed TEXT NOT NULL,
                                         at_ms INTEGER NOT NULL);",
    },
];

/// The rules of a log the home cannot read: it keeps order and nothing else.
#[derive(Debug)]
pub struct Blind;

impl Rules for Blind {
    type State = ();
    type Command = Value;
    type Ack = ();
    type Event = ();
    const VERSION: u32 = 1;

    fn apply(&mut (): &mut (), _: &Stamp, _: &Value) -> Outcome<(), ()> {
        Outcome {
            ack: (),
            events: Vec::new(),
            changed: false,
        }
    }
}

/// The sealed projects' logs, opened on first use.
#[derive(Debug)]
pub struct BlindLogs {
    dir: PathBuf,
    open: Mutex<HashMap<String, Sequencer<Blind>>>,
}

impl BlindLogs {
    pub fn new(dir: PathBuf) -> Arc<BlindLogs> {
        Arc::new(BlindLogs {
            dir,
            open: Mutex::new(HashMap::new()),
        })
    }

    pub fn with<T>(
        &self,
        project: &str,
        f: impl FnOnce(&mut Sequencer<Blind>) -> Result<T, RpcError>,
    ) -> Result<T, RpcError> {
        check_project_id(project)?;
        let mut open = self
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !open.contains_key(project) {
            std::fs::create_dir_all(&self.dir).map_err(|e| RpcError::internal(e.to_string()))?;
            open.insert(
                project.to_owned(),
                Sequencer::open(&self.dir.join(format!("{project}.db")))?,
            );
        }
        f(open.get_mut(project).expect("just inserted"))
    }
}

/// A sealed project's id is `s-` and URL-safe base64, as `sealed.create`
/// makes it; anything else never reaches a file path.
pub fn check_project_id(id: &str) -> Result<(), RpcError> {
    let ok = id.strip_prefix("s-").is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 32
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    });
    if ok {
        Ok(())
    } else {
        Err(RpcError::invalid_params("not a sealed project id"))
    }
}

/// The team a hosted sealed project belongs to, or not found.
pub fn project_team(conn: &Connection, project: &str) -> Result<String, RpcError> {
    check_project_id(project)?;
    conn.query_row(
        "SELECT team FROM hosted_projects WHERE id = ?1",
        [project],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| RpcError::not_found("no such sealed project"))
}

pub fn json<T: Serialize>(v: &T) -> Result<String, RpcError> {
    serde_json::to_string(v).map_err(|e| RpcError::internal(e.to_string()))
}

pub fn parse<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, RpcError> {
    serde_json::from_str(text).map_err(|e| RpcError::internal(e.to_string()))
}

/// The team's device list as stored.
pub fn chain(conn: &Connection, team: &str) -> Result<Vec<Stored>, RpcError> {
    let mut stmt = conn.prepare("SELECT stored FROM hosted_roster WHERE team = ?1 ORDER BY n")?;
    let rows = stmt.query_map([team], |r| r.get::<_, String>(0))?;
    rows.map(|r| parse(&r?)).collect()
}

/// The hash of the last entry of the team's device list.
pub fn head(conn: &Connection, team: &str) -> Result<Option<String>, RpcError> {
    let last: Option<String> = conn
        .query_row(
            "SELECT stored FROM hosted_roster WHERE team = ?1 ORDER BY n DESC LIMIT 1",
            [team],
            |r| r.get(0),
        )
        .optional()?;
    last.map(|text| roster::hash(&parse::<Stored>(&text)?.entry).map_err(|e| invalid(&e)))
        .transpose()
}

/// Not found unless this home hosts `team`.
pub fn hosted(conn: &Connection, team: &str) -> Result<(), RpcError> {
    let found: Option<String> = conn
        .query_row("SELECT id FROM hosted_teams WHERE id = ?1", [team], |r| {
            r.get(0)
        })
        .optional()?;
    found
        .map(|_| ())
        .ok_or_else(|| RpcError::not_found(format!("this core hosts no team `{team}`")))
}

/// The key team this home hosts, if one was founded here.
pub fn hosted_team(conn: &Connection) -> Result<Option<String>, RpcError> {
    Ok(conn
        .query_row("SELECT id FROM hosted_teams LIMIT 1", [], |r| r.get(0))
        .optional()?)
}

pub fn invalid(e: &keys::KeyError) -> RpcError {
    RpcError::invalid_params(format!("refused: {e}"))
}

/// Remember that the account device in `row` proved it holds `device`.
pub fn bind_keys_device(conn: &Connection, row: Option<i64>, device: &str) -> Result<(), RpcError> {
    if let Some(row) = row {
        conn.execute(
            "INSERT OR IGNORE INTO device_keys (account_row, keys_device) VALUES (?1, ?2)",
            (row, device),
        )?;
    }
    Ok(())
}

pub fn keys_devices(conn: &Connection, row: i64) -> Result<Vec<String>, RpcError> {
    let mut stmt = conn.prepare(
        "SELECT keys_device FROM device_keys WHERE account_row = ?1 ORDER BY keys_device",
    )?;
    let rows = stmt.query_map([row], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A generic answer for the home's plumbing methods, exactly as the core's
/// blind home gives it.
#[derive(Debug, Default, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<u64>,
}

impl Reply {
    pub fn entries(entries: Vec<Value>) -> Reply {
        Reply {
            entries: Some(entries),
            ..Reply::default()
        }
    }
    pub fn value(value: Value) -> Reply {
        Reply {
            value: Some(value),
            ..Reply::default()
        }
    }
    pub fn n(n: u64) -> Reply {
        Reply {
            n: Some(n),
            ..Reply::default()
        }
    }
}
