//! Running the server: importing a team exported elsewhere, and backing the
//! data directory up while it serves.

use std::path::Path;

use kernel::rpc::RpcError;
use serde_json::Value;

use crate::accounts::{Accounts, Role};
use crate::clock::Clock;
use crate::home::Homes;

/// Import a team's bundle into the data directory. Returns the path of an
/// admin invite (`/join/<token>`): whoever opens it signed in becomes the
/// team's admin here, and then signs its cores in again.
pub fn import(data_dir: &Path, bundle: &Value) -> Result<String, RpcError> {
    let clock = Clock::system();
    let accounts = Accounts::open(data_dir, clock.clone())?;
    let id = bundle["team"]["id"].as_str().unwrap_or_default();
    let name = bundle["team"]["name"].as_str().unwrap_or("Imported team");
    let homes = Homes::new(data_dir, clock);
    if homes.root().join(id).exists() {
        return Err(RpcError::conflict(format!("team `{id}` is already here")));
    }
    let home = homes.get(id)?;
    crate::home::export::import(&home, bundle)?;
    let team = accounts.import_team(id, name)?;
    accounts
        .create_invite(&team.id, "import", Role::Admin)
        .map(|token| format!("/join/{token}"))
}

/// Every database file under the data directory.
fn databases(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            databases(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "db") {
            out.push(path);
        }
    }
    Ok(())
}

/// Copy every database under `data_dir` into `out` (same layout), each a
/// consistent copy taken with SQLite's `VACUUM INTO` while the server keeps
/// serving. Returns how many were copied. `out` must not exist yet.
pub fn backup(data_dir: &Path, out: &Path) -> Result<usize, String> {
    if out.exists() {
        return Err(format!("{} already exists", out.display()));
    }
    let mut files = Vec::new();
    databases(data_dir, &mut files).map_err(|e| e.to_string())?;
    for file in &files {
        let rel = file.strip_prefix(data_dir).map_err(|e| e.to_string())?;
        let target = out.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let conn =
            rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| format!("{}: {e}", file.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        let target = target.to_str().ok_or("a backup path that is not UTF-8")?;
        conn.execute("VACUUM INTO ?1", [target])
            .map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(files.len())
}
