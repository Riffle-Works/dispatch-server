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
use super::store::{Reply, bind_keys_device, hosted, json as to_json, parse, project_team};
use super::verify::member_signed;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HelloParams {
    project: String,
    after: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SubmitParams {
    project: String,
    sealed: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SnapshotParams {
    project: String,
    n: u64,
    sealed: Value,
}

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
    let snapshot: Option<(u64, String, i64)> = ctx.kernel.read(|conn| {
        project_team(conn, &p.project)?;
        Ok(conn
            .query_row(
                "SELECT n, sealed, at_ms FROM hosted_snapshots WHERE project = ?1",
                [&p.project],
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
    if let Some((n, sealed, at_ms)) = snapshot.filter(|(n, ..)| p.after < *n || p.after == 0) {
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
fn submit(ctx: &Ctx<'_>, parts: &Parts, p: &SubmitParams) -> Result<Reply, RpcError> {
    let sealed = sealed_of(&p.sealed)?;
    ctx.kernel.read(|conn| {
        let team = project_team(conn, &p.project)?;
        if team != sealed.header.team || sealed.header.project != p.project {
            return Err(RpcError::not_found("no such sealed project for that team"));
        }
        member_signed(conn, &team, &sealed)
    })?;
    let (n, fresh) = parts.logs.with(&p.project, |log| {
        let submitted = log.submit(
            &sealed.header.outer,
            &sealed.header.device,
            parts.clock.now(),
            &p.sealed,
        )?;
        Ok((log.last(), !submitted.duplicate))
    })?;
    // A new change signed by a key device proves this connection holds it.
    // A resent one proves nothing: anyone in the team can read it back.
    if fresh {
        ctx.kernel.write(|w| {
            bind_keys_device(w.conn(), ctx.caller.session_row(), &sealed.header.device)
        })?;
    }
    parts.notify("sealed.lined", &json!({ "project": p.project, "n": n }));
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
        let stored = w.conn().execute(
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
        if stored > 0 {
            bind_keys_device(w.conn(), ctx.caller.session_row(), &sealed.header.device)?;
        }
        Ok(Reply::n(p.n))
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
