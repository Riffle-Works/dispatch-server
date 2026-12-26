//! The `sealed.*` methods: each sealed project's ordered log of bytes the
//! server cannot read, and its latest sealed snapshot. A change lined up is
//! announced to every connected device of the team (`sealed.lined`), so
//! they need not wait for their next poll.

use std::sync::Arc;

use kernel::methods::{Access, Ctx, MethodTable, method};
use kernel::rpc::RpcError;
use keys::seal::Sealed;
use rusqlite::OptionalExtension;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Parts;
use super::blind::TeamParams;
use super::store::{Reply, hosted, json as to_json, parse, project_team};
use super::verify::member_signed;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HelloParams {
    project: String,
    after: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct SubmitParams {
    pub(super) project: String,
    sealed: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SnapshotParams {
    project: String,
    n: u64,
    sealed: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AboutParams {
    project: String,
    sealed: Value,
}

/// The outer id a project's sealed description is under, as cores seal it.
const ABOUT: &str = "about";

/// The largest description kept: a name and a repo's address fit well within.
const ABOUT_MAX: usize = 16 * 1024;

/// Entries one `sealed.hello` hands out at most.
const PAGE: u32 = 2000;

fn sealed_of(value: &Value) -> Result<Sealed, RpcError> {
    serde_json::from_value(value.clone()).map_err(|e| RpcError::invalid_params(e.to_string()))
}

fn create(ctx: &Ctx<'_>, parts: &Parts, p: &TeamParams) -> Result<Reply, RpcError> {
    let id = format!("s-{}", keys::b64(&keys::random::<6>()));
    ctx.kernel.write(|w| {
        hosted(w.conn(), &p.team)?;
        w.conn().execute(
            "INSERT INTO hosted_projects (id, team, created_ms) VALUES (?1, ?2, ?3)",
            (&id, &p.team, parts.clock.now()),
        )?;
        Ok(Reply::value(Value::from(id.clone())))
    })
}

fn hello(ctx: &Ctx<'_>, parts: &Parts, p: &HelloParams) -> Result<Reply, RpcError> {
    // Every linked core asks each second and is nearly always up to date, so
    // `n` decides inside the statement: SQLite reads the snapshot itself,
    // often megabytes, only for a caller behind it. One statement, so no
    // newer snapshot can land between the two.
    let snapshot: Option<(u64, String, i64)> = ctx.kernel.read(|conn| {
        project_team(conn, &p.project)?;
        Ok(conn
            .query_row(
                "SELECT n, sealed, at_ms FROM hosted_snapshots
                 WHERE project = ?1 AND (?2 < n OR ?2 = 0)",
                (&p.project, i64::try_from(p.after).unwrap_or(i64::MAX)),
                |r| {
                    Ok((
                        u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                        r.get(1)?,
                        r.get(2)?,
                    ))
                },
            )
            .optional()?)
    })?;
    let mut reply = Reply::entries(Vec::new());
    let mut after = p.after;
    if let Some((n, sealed, at_ms)) = snapshot {
        reply.value = Some(json!({ "n": n, "sealed": parse::<Value>(&sealed)?, "atMs": at_ms }));
        after = n;
    }
    let entries = parts
        .logs
        .with(&p.project, |log| log.entries_after(after, PAGE))?;
    reply.entries = Some(
        entries
            .iter()
            .map(|e| serde_json::to_value(e).unwrap_or_default())
            .collect(),
    );
    Ok(reply)
}

/// Line up one sealed change. It must be signed by a device on the team's
/// current device list: a removed device's changes, or a member's id named
/// by someone else, stop here, not only at every other device.
pub(super) fn line_up(ctx: &Ctx<'_>, parts: &Parts, p: &SubmitParams) -> Result<u64, RpcError> {
    let sealed = sealed_of(&p.sealed)?;
    ctx.kernel.read(|conn| {
        let team = project_team(conn, &p.project)?;
        if team != sealed.header.team || sealed.header.project != p.project {
            return Err(RpcError::not_found("no such sealed project for that team"));
        }
        member_signed(conn, &team, &sealed)
    })?;
    // A signed change says who made it, not who uploads it (any member can
    // relay one), so it binds no key device to this connection.
    parts.logs.with(&p.project, |log| {
        log.submit(
            &sealed.header.outer,
            &sealed.header.device,
            parts.clock.now(),
            &p.sealed,
        )?;
        Ok(log.last())
    })
}

/// Tell the team's connected devices that `project`'s log reaches `n`.
pub(super) fn announce(parts: &Parts, project: &str, n: u64) {
    parts.notify("sealed.lined", &json!({ "project": project, "n": n }));
}

fn submit(ctx: &Ctx<'_>, parts: &Parts, p: &SubmitParams) -> Result<Reply, RpcError> {
    let n = line_up(ctx, parts, p)?;
    announce(parts, &p.project, n);
    Ok(Reply::n(n))
}

fn put_snapshot(ctx: &Ctx<'_>, parts: &Parts, p: &SnapshotParams) -> Result<Reply, RpcError> {
    let sealed = sealed_of(&p.sealed)?;
    let last = parts.logs.with(&p.project, |log| Ok(log.last()))?;
    if p.n > last {
        return Err(RpcError::invalid_params(format!(
            "a snapshot at {} is past the log's last entry, {last}",
            p.n
        )));
    }
    ctx.kernel.write(|w| {
        let team = project_team(w.conn(), &p.project)?;
        if team != sealed.header.team
            || sealed.header.project != p.project
            || sealed.header.outer != format!("snapshot-{}", p.n)
        {
            return Err(RpcError::invalid_params(
                "the snapshot is for another team, project or position",
            ));
        }
        member_signed(w.conn(), &team, &sealed)?;
        w.conn().execute(
            "INSERT INTO hosted_snapshots (project, n, sealed, at_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (project) DO UPDATE SET n = excluded.n, sealed = excluded.sealed,
                                                 at_ms = excluded.at_ms
             WHERE excluded.n > hosted_snapshots.n",
            (
                &p.project,
                i64::try_from(p.n).unwrap_or(i64::MAX),
                to_json(&p.sealed)?,
                parts.clock.now(),
            ),
        )?;
        Ok(Reply::n(p.n))
    })
}

/// The team's sealed projects, oldest first, each with its sealed
/// description and when it was stored (none until a member leaves one).
fn list(ctx: &Ctx<'_>, p: &TeamParams) -> Result<Reply, RpcError> {
    ctx.kernel.read(|conn| {
        hosted(conn, &p.team)?;
        let mut stmt = conn.prepare(
            "SELECT p.id, p.created_ms, a.sealed, a.at_ms FROM hosted_projects p
             LEFT JOIN hosted_about a ON a.project = p.id
             WHERE p.team = ?1 ORDER BY p.created_ms, p.id",
        )?;
        let rows = stmt.query_map([&p.team], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (project, created_ms, sealed, at_ms) = row?;
            let about = sealed.as_deref().map(parse::<Value>).transpose()?;
            entries.push(json!({ "project": project, "createdMs": created_ms,
                                 "about": about, "aboutMs": at_ms }));
        }
        Ok(Reply::entries(entries))
    })
}

/// Keep what a project is, sealed and signed by a member like any change.
fn put_about(ctx: &Ctx<'_>, parts: &Parts, p: &AboutParams) -> Result<Reply, RpcError> {
    let sealed = sealed_of(&p.sealed)?;
    let text = to_json(&p.sealed)?;
    if text.len() > ABOUT_MAX {
        return Err(RpcError::invalid_params("the description is too long"));
    }
    ctx.kernel.write(|w| {
        let team = project_team(w.conn(), &p.project)?;
        if team != sealed.header.team
            || sealed.header.project != p.project
            || sealed.header.outer != ABOUT
        {
            return Err(RpcError::invalid_params(
                "this describes another team or project",
            ));
        }
        member_signed(w.conn(), &team, &sealed)?;
        w.conn().execute(
            "INSERT OR REPLACE INTO hosted_about (project, sealed, at_ms) VALUES (?1, ?2, ?3)",
            (&p.project, text, parts.clock.now()),
        )?;
        Ok(Reply::n(1))
    })
}

/// Register the sealed projects' methods. A snapshot, too, must be signed by
/// a member, and cannot claim a position the log has not reached.
pub fn register(table: &mut MethodTable, parts: &Arc<Parts>) {
    let p = parts.clone();
    table.add(
        method(
            "sealed.create",
            "Make a sealed project for a hosted team.",
            move |ctx, params: TeamParams| create(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    table.add(
        method(
            "sealed.list",
            "A hosted team's sealed projects, each with what it is, sealed.",
            |ctx, params: TeamParams| list(ctx, &params),
        )
        .access(Access::Session),
    );
    let p = parts.clone();
    table.add(
        method(
            "sealed.putAbout",
            "Keep what a sealed project is (its name and repo), sealed.",
            move |ctx, params: AboutParams| put_about(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    let p = parts.clone();
    table.add(
        method(
            "sealed.hello",
            "A sealed project's entries after `after`, and its snapshot when behind it.",
            move |ctx, params: HelloParams| hello(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    let p = parts.clone();
    table.add(
        method(
            "sealed.submit",
            "Line up one sealed change.",
            move |ctx, params: SubmitParams| submit(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    let p = parts.clone();
    table.add(
        method(
            "sealed.putSnapshot",
            "Keep a sealed snapshot of a project at entry `n`.",
            move |ctx, params: SnapshotParams| put_snapshot(ctx, &p, &params),
        )
        .access(Access::Session),
    );
}
