//! Export a team's home whole, and import it onto another server.
//!
//! The bundle is every row the home keeps and every entry of every log, all
//! still sealed: paying is never tied to reading, so a team that leaves the
//! hosted service takes its sealed data and serves it from its own server.

use std::collections::BTreeMap;

use kernel::rpc::RpcError;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};

use super::Home;

/// The tables a bundle carries, in the order they import. Which account
/// device holds which key device (`device_keys`) stays behind: accounts and
/// device tokens do not move, so devices sign in and prove themselves again.
const TABLES: &[&str] = &[
    "hosted_teams",
    "hosted_roster",
    "hosted_envelopes",
    "hosted_invites",
    "hosted_projects",
    "hosted_snapshots",
    "hosted_about",
    "run_logs",
];

/// The bundle's format, for a later reader.
const FORMAT: u64 = 1;

fn to_json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Value::from(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
    }
}

fn dump(conn: &rusqlite::Connection, table: &str) -> Result<Vec<Value>, RpcError> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut obj = Map::new();
        for (i, name) in names.iter().enumerate() {
            obj.insert(name.clone(), to_json(row.get_ref(i)?));
        }
        out.push(Value::Object(obj));
    }
    Ok(out)
}

/// Every sealed row and log entry of a home, with the team's name.
pub fn export(home: &Home, name: &str) -> Result<Value, RpcError> {
    let tables: BTreeMap<&str, Vec<Value>> = home.kernel.read(|conn| {
        TABLES
            .iter()
            .map(|t| Ok((*t, dump(conn, t)?)))
            .collect::<Result<_, RpcError>>()
    })?;
    let projects: Vec<String> = home.kernel.read(|conn| {
        let mut stmt = conn.prepare("SELECT id FROM hosted_projects ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })?;
    let mut logs = Map::new();
    for project in projects {
        let entries = home
            .parts
            .logs
            .with(&project, |log| log.entries_after(0, u32::MAX))?;
        logs.insert(project, serde_json::to_value(entries).unwrap_or_default());
    }
    let line = home.parts.line.after(0, u32::MAX)?;
    Ok(json!({
        "format": FORMAT,
        "team": { "id": home.parts.team, "name": name },
        "tables": tables,
        "logs": logs,
        "line": line,
    }))
}

fn sql_value(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Number(n) => n.as_i64().map_or(
            rusqlite::types::Value::Null,
            rusqlite::types::Value::Integer,
        ),
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        _ => rusqlite::types::Value::Null,
    }
}

/// Fill an empty home from a bundle.
pub fn import(home: &Home, bundle: &Value) -> Result<(), RpcError> {
    if bundle["format"] != FORMAT {
        return Err(RpcError::invalid_params("not a bundle this server reads"));
    }
    home.kernel.write(|w| {
        for table in TABLES {
            for row in bundle["tables"][table].as_array().into_iter().flatten() {
                let Some(obj) = row.as_object() else { continue };
                let cols: Vec<&str> = obj.keys().map(String::as_str).collect();
                // Column names come from the bundle; only plain names reach SQL.
                if !cols.iter().all(|c| {
                    !c.is_empty() && c.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_')
                }) {
                    return Err(RpcError::invalid_params(
                        "a bundle column is not a column name",
                    ));
                }
                let marks: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
                let values: Vec<rusqlite::types::Value> = obj.values().map(sql_value).collect();
                w.conn().execute(
                    &format!(
                        "INSERT INTO {table} ({}) VALUES ({})",
                        cols.join(", "),
                        marks.join(", ")
                    ),
                    rusqlite::params_from_iter(values),
                )?;
            }
        }
        Ok(())
    })?;
    let bad = |e: serde_json::Error| RpcError::invalid_params(e.to_string());
    if let Some(logs) = bundle["logs"].as_object() {
        for (project, entries) in logs {
            let entries: Vec<sequence::Entry> =
                serde_json::from_value(entries.clone()).map_err(bad)?;
            home.parts.logs.with(project, |log| {
                entries.iter().try_for_each(|e| log.append(e).map(|_| ()))
            })?;
        }
    }
    let line: Vec<sequence::Entry> = serde_json::from_value(bundle["line"].clone()).map_err(bad)?;
    line.iter().try_for_each(|e| home.parts.line.restore(e))
}
