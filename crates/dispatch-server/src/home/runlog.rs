//! Sealed run logs: an agent's live transcript, streamed in sealed chunks a
//! run's machine appends and teammates read. Kept 30 days, then deleted.

use std::sync::Arc;

use kernel::methods::{Access, Ctx, MethodTable, method};
use kernel::rpc::RpcError;
use keys::seal::Sealed;
use rusqlite::Connection;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Parts;
use super::store::{Reply, hosted_team, json as to_json, parse};
use super::verify::member_signed;

/// How long a sealed run log is kept.
pub const RETENTION_MS: i64 = 30 * 86_400_000;

/// The oldest time a run log entry may have at `now`.
pub fn cutoff(now: i64) -> i64 {
    now - RETENTION_MS
}

/// Delete run log entries older than the retention; returns how many.
pub fn sweep(conn: &Connection, now: i64) -> Result<usize, RpcError> {
    Ok(conn.execute("DELETE FROM run_logs WHERE at_ms < ?1", [cutoff(now)])?)
}

fn check_run(run: &str) -> Result<(), RpcError> {
    let ok = !run.is_empty()
        && run.len() <= 64
        && run
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(RpcError::invalid_params("not a run id"))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AppendParams {
    /// The run's id, as its machine names it.
    run: String,
    /// One sealed chunk of the run's log.
    sealed: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReadParams {
    run: String,
    after: u64,
}

fn append(ctx: &Ctx<'_>, parts: &Parts, p: &AppendParams) -> Result<Reply, RpcError> {
    check_run(&p.run)?;
    let sealed: Sealed = serde_json::from_value(p.sealed.clone())
        .map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let n = ctx.kernel.write(|w| {
        if hosted_team(w.conn())?.as_deref() != Some(sealed.header.team.as_str()) {
            return Err(RpcError::not_found("no such team here"));
        }
        member_signed(w.conn(), &sealed.header.team, &sealed)?;
        let n: i64 = w.conn().query_row(
            "SELECT coalesce(max(n), 0) + 1 FROM run_logs WHERE run = ?1",
            [&p.run],
            |r| r.get(0),
        )?;
        w.conn().execute(
            "INSERT INTO run_logs (run, n, sealed, at_ms) VALUES (?1, ?2, ?3, ?4)",
            (&p.run, n, to_json(&p.sealed)?, parts.clock.now()),
        )?;
        Ok(u64::try_from(n).unwrap_or(0))
    })?;
    parts.notify("runlog.appended", &json!({ "run": p.run, "n": n }));
    Ok(Reply::n(n))
}

fn read(ctx: &Ctx<'_>, p: &ReadParams) -> Result<Reply, RpcError> {
    check_run(&p.run)?;
    ctx.kernel.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT n, sealed, at_ms FROM run_logs WHERE run = ?1 AND n > ?2 ORDER BY n LIMIT 500",
        )?;
        let after = i64::try_from(p.after).unwrap_or(i64::MAX);
        let rows = stmt.query_map((&p.run, after), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (n, sealed, at_ms) = row?;
            entries.push(json!({ "n": n, "sealed": parse::<Value>(&sealed)?, "atMs": at_ms }));
        }
        Ok(Reply::entries(entries))
    })
}

pub fn register(table: &mut MethodTable, parts: &Arc<Parts>) {
    let p = parts.clone();
    table.add(
        method(
            "runlog.append",
            "Add one sealed chunk to a run's log. Kept 30 days.",
            move |ctx, params: AppendParams| append(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    table.add(
        method(
            "runlog.read",
            "A run's sealed chunks after `after`.",
            |ctx, p: ReadParams| read(ctx, &p),
        )
        .access(Access::Session),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_older_than_thirty_days_are_swept() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE run_logs (run TEXT, n INTEGER, sealed TEXT, at_ms INTEGER);
             INSERT INTO run_logs VALUES ('r', 1, '{}', 0), ('r', 2, '{}', 1000);",
        )
        .unwrap();
        let now = RETENTION_MS + 500;
        assert_eq!(sweep(&conn, now).unwrap(), 1);
        let left: i64 = conn
            .query_row("SELECT count(*) FROM run_logs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);
        assert!(check_run("../x").is_err());
    }
}
