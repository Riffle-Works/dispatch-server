//! Each team's home: dispatch-core's blind home, one per team.
//!
//! A team's home is its own directory, `teams/<team>/`: `team.db` (the
//! signed device list, key envelopes, sealed invites, sealed snapshots and
//! sealed run logs), `line.db` (the facts the server writes in the clear) and
//! one `logs/<project>.db` per sealed project. A request reaches a home only
//! through the team its device token is bound to, so a home never sees
//! another team's ids, let alone rows.

mod blind;
pub mod export;
mod line;
mod many;
pub mod presence;
mod runlog;
mod sealed;
mod store;
mod verify;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kernel::events::EventConfig;
use kernel::methods::MethodTable;
use kernel::rpc::RpcError;
use kernel::{CoreInfo, Kernel};
use tokio::sync::broadcast;

pub use line::{Fact, Line};
pub use many::SUBMIT_MANY;
pub use runlog::{RETENTION_MS, sweep as sweep_runs};
pub use store::{Blind, BlindLogs};

use crate::clock::Clock;
use presence::Presence;

/// Something a home tells its connected devices.
#[derive(Debug, Clone)]
pub enum Notice {
    /// A JSON-RPC notification to forward as is.
    Text(String),
    /// Close the connection of the device in this row: it was signed out.
    Kick(i64),
}

/// What a team's method handlers share besides the kernel.
#[derive(Debug)]
pub struct Parts {
    /// The account team this home belongs to.
    pub team: String,
    pub dir: PathBuf,
    pub logs: Arc<BlindLogs>,
    pub line: Line,
    pub hub: broadcast::Sender<Notice>,
    pub clock: Clock,
    pub presence: Mutex<Presence>,
    /// The key device the line last named to lead.
    pub lead: Mutex<Option<String>>,
}

impl Parts {
    /// The key team this home hosts, read from its own database, or none
    /// before a device founds one here.
    pub fn keys_team(&self) -> Result<Option<String>, RpcError> {
        let conn = rusqlite::Connection::open_with_flags(
            self.dir.join("team.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| RpcError::internal(format!("open team.db: {e}")))?;
        store::hosted_team(&conn)
    }

    /// Tell every connected device of the team. Nobody listening is fine.
    pub fn notify(&self, method: &str, params: &serde_json::Value) {
        let text = kernel::rpc::notification(method, params).to_string();
        let _ = self.hub.send(Notice::Text(text));
    }
}

/// One team's home: its kernel (the method table over `team.db`) and parts.
#[derive(Debug)]
pub struct Home {
    pub kernel: Kernel,
    pub parts: Arc<Parts>,
}

impl Home {
    fn open(root: &Path, team: &str, clock: Clock) -> Result<Home, RpcError> {
        let dir = root.join(team);
        std::fs::create_dir_all(&dir).map_err(|e| RpcError::internal(e.to_string()))?;
        let (hub, _) = broadcast::channel(256);
        let line = Line::open(&dir.join("line.db"))?;
        let lead = Mutex::new(line.last_lead()?);
        let parts = Arc::new(Parts {
            team: team.to_owned(),
            logs: BlindLogs::new(dir.join("logs")),
            line,
            lead,
            dir: dir.clone(),
            hub,
            clock,
            presence: Mutex::new(Presence::default()),
        });
        let mut table = MethodTable::new();
        blind::register(&mut table, &parts);
        sealed::register(&mut table, &parts);
        many::register(&mut table, &parts);
        runlog::register(&mut table, &parts);
        line::register(&mut table, &parts);
        let info = CoreInfo {
            name: "dispatch-server".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            session: team.to_owned(),
        };
        let kernel = Kernel::open(info, table, &dir.join("team.db"), EventConfig::default())?;
        // Deleted rows (a taken invite, an expired run log) are overwritten,
        // not left in free pages.
        kernel.read(|conn| Ok(conn.pragma_update(None, "secure_delete", "ON")?))?;
        Ok(Home { kernel, parts })
    }

    /// Bind a key device to the account device in `row`, if the key device
    /// is on the team's verified list and signed `message` (`sig`).
    /// Which of `keys` are on the team's verified device list now. A device
    /// removed after it proved itself is no longer on it.
    pub fn on_roster(
        &self,
        keys: impl IntoIterator<Item = String>,
    ) -> Result<std::collections::BTreeSet<String>, RpcError> {
        self.kernel.read(|conn| {
            let Some(team) = store::hosted_team(conn)? else {
                return Ok(std::collections::BTreeSet::new());
            };
            let list = keys::roster::verify(&store::chain(conn, &team)?)
                .map_err(|e| RpcError::internal(format!("the stored device list: {e}")))?;
            Ok(keys
                .into_iter()
                .filter(|k| list.device(k).is_some())
                .collect())
        })
    }

    pub fn bind_proven(
        &self,
        row: i64,
        device: &str,
        message: &[u8],
        sig: &str,
    ) -> Result<(), RpcError> {
        let refused = |m: &str| RpcError::new(kernel::rpc::ErrorKind::Forbidden, m);
        self.kernel.write(|w| {
            let team = store::hosted_team(w.conn())?
                .ok_or_else(|| RpcError::not_found("this team's keys are not founded yet"))?;
            let list = keys::roster::verify(&store::chain(w.conn(), &team)?)
                .map_err(|e| RpcError::internal(format!("the stored device list: {e}")))?;
            let key = list
                .device(device)
                .ok_or_else(|| refused("that device is not on the team's device list"))?;
            key.verify(message, sig)
                .map_err(|_| refused("the proof's signature does not verify"))?;
            store::bind_keys_device(w.conn(), Some(row), device)
        })
    }

    /// The key devices this account device has proved it holds.
    pub fn keys_devices(&self, row: i64) -> Result<Vec<String>, RpcError> {
        self.kernel.read(|conn| store::keys_devices(conn, row))
    }
}

/// Every team's home, opened on first use.
#[derive(Debug)]
pub struct Homes {
    root: PathBuf,
    clock: Clock,
    open: Mutex<HashMap<String, Arc<Home>>>,
}

impl Homes {
    pub fn new(data_dir: &Path, clock: Clock) -> Homes {
        Homes {
            root: data_dir.join("teams"),
            clock,
            open: Mutex::new(HashMap::new()),
        }
    }

    /// Where team homes live.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A team's home. `team` is an id this server made (from a device token
    /// or the account database), never one taken from a request's params.
    pub fn get(&self, team: &str) -> Result<Arc<Home>, RpcError> {
        if !team.starts_with("team_") || !team[5..].chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(RpcError::invalid_params("not a team id"));
        }
        let mut open = self
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(home) = open.get(team) {
            return Ok(home.clone());
        }
        let home = Arc::new(Home::open(&self.root, team, self.clock.clone())?);
        open.insert(team.to_owned(), home.clone());
        Ok(home)
    }

    /// The homes open now, for the liveness and retention sweeps.
    pub fn opened(&self) -> Vec<Arc<Home>> {
        self.open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Close a team's home and delete its directory: the team is gone.
    pub fn delete(&self, team: &str) -> Result<(), RpcError> {
        let home = self
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(team);
        if let Some(home) = home {
            let _ = home.parts.hub.send(Notice::Kick(-1));
        }
        let dir = self.root.join(team);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| RpcError::internal(e.to_string()))?;
        }
        Ok(())
    }
}
