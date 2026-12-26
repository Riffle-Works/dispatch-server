//! The `team.*` methods: the signed device list, key envelopes and sealed
//! invites, answered exactly as dispatch-core's blind home answers them.
//!
//! The server adds one rule: a team's home hosts one key team, founded by the
//! first device to call `team.host`. And it notes which account device holds
//! which key device: the founder's, the device admitting itself with an
//! invite credential (both fresh entries the server sees first, signed by
//! that device and sent over its own connection), and any device that
//! answers its connection's challenge (`link.prove`).

use std::sync::Arc;

use kernel::methods::{Access, Ctx, MethodTable, method};
use kernel::rpc::RpcError;
use keys::envelope::Envelope;
use keys::roster::{self, Body, Entry as RosterEntry, Stored};
use rusqlite::OptionalExtension;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use super::Parts;
use super::store::{
    MIGRATIONS, Reply, bind_keys_device, chain, head, hosted, hosted_team, invalid, json, parse,
};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HostParams {
    /// The device list's founding entry.
    founding: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TeamParams {
    pub team: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RosterParams {
    team: String,
    /// The hash of the last entry of the list the caller has. When the list
    /// still ends there, the answer is that hash as `value`, and no entries.
    #[serde(default)]
    have: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AppendParams {
    team: String,
    entry: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PutEnvelopesParams {
    team: String,
    envelopes: Vec<Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EnvelopesParams {
    team: String,
    device: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PutInviteParams {
    team: String,
    id: String,
    sealed: Value,
    expires_ms: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TakeInviteParams {
    id: String,
}

fn bad(e: &serde_json::Error) -> RpcError {
    RpcError::invalid_params(e.to_string())
}

fn host(ctx: &Ctx<'_>, parts: &Parts, p: &HostParams) -> Result<Reply, RpcError> {
    let entry: RosterEntry = serde_json::from_value(p.founding.clone()).map_err(|e| bad(&e))?;
    let stored = Stored {
        entry,
        at_ms: parts.clock.now(),
    };
    let list = roster::verify(std::slice::from_ref(&stored)).map_err(|e| invalid(&e))?;
    let founder = match &stored.entry.body {
        Body::Found { founder, .. } => founder.id.clone(),
        _ => return Err(RpcError::invalid_params("not a founding entry")),
    };
    ctx.kernel.write(|w| {
        if let Some(existing) = hosted_team(w.conn())? {
            return Err(RpcError::conflict(format!(
                "this team's home already hosts `{existing}`"
            )));
        }
        w.conn().execute(
            "INSERT INTO hosted_teams (id, created_ms) VALUES (?1, ?2)",
            (&list.team, stored.at_ms),
        )?;
        w.conn().execute(
            "INSERT INTO hosted_roster (team, n, stored) VALUES (?1, 1, ?2)",
            (&list.team, json(&stored)?),
        )?;
        bind_keys_device(w.conn(), ctx.caller.session_row(), &founder)?;
        Ok(Reply::value(Value::from(list.team.clone())))
    })
}

/// The team's device list; or its head alone, when that is what the caller
/// has.
fn team_roster(ctx: &Ctx<'_>, p: &RosterParams) -> Result<Reply, RpcError> {
    ctx.kernel.read(|conn| {
        hosted(conn, &p.team)?;
        if let Some(have) = &p.have
            && head(conn, &p.team)?.as_ref() == Some(have)
        {
            return Ok(Reply::value(Value::from(have.clone())));
        }
        Ok(Reply::entries(
            chain(conn, &p.team)?
                .iter()
                .map(|s| serde_json::to_value(s).unwrap_or_default())
                .collect(),
        ))
    })
}

fn append(ctx: &Ctx<'_>, parts: &Parts, p: &AppendParams) -> Result<Reply, RpcError> {
    let entry: RosterEntry = serde_json::from_value(p.entry.clone()).map_err(|e| bad(&e))?;
    ctx.kernel.write(|w| {
        hosted(w.conn(), &p.team)?;
        let mut chain = chain(w.conn(), &p.team)?;
        chain.push(Stored {
            entry,
            at_ms: parts.clock.now(),
        });
        roster::verify(&chain).map_err(|e| invalid(&e))?;
        let n = chain.len();
        let stored = chain.pop().expect("just pushed");
        w.conn().execute(
            "INSERT INTO hosted_roster (team, n, stored) VALUES (?1, ?2, ?3)",
            (
                &p.team,
                i64::try_from(n).unwrap_or(i64::MAX),
                json(&stored)?,
            ),
        )?;
        // A device admitting itself (with an invite credential) signed this
        // fresh entry, which cannot be appended twice, so this connection
        // holds it. A member admitting another device proves nothing about
        // who will hold it; that device proves itself with `link.prove`.
        if let Body::Admit { device, .. } = &stored.entry.body
            && stored.entry.by == device.id
        {
            bind_keys_device(w.conn(), ctx.caller.session_row(), &device.id)?;
        }
        Ok(Reply::n(u64::try_from(n).unwrap_or(0)))
    })
}

fn put_envelopes(ctx: &Ctx<'_>, p: &PutEnvelopesParams) -> Result<Reply, RpcError> {
    ctx.kernel.write(|w| {
        hosted(w.conn(), &p.team)?;
        let list = roster::verify(&chain(w.conn(), &p.team)?).map_err(|e| invalid(&e))?;
        for raw in &p.envelopes {
            let env: Envelope = serde_json::from_value(raw.clone()).map_err(|e| bad(&e))?;
            if env.team != p.team || list.device(&env.by).is_none() {
                return Err(RpcError::invalid_params(
                    "an envelope is for another team or from a non-member",
                ));
            }
            w.conn().execute(
                "INSERT OR REPLACE INTO hosted_envelopes (team, epoch, device, envelope)
                 VALUES (?1, ?2, ?3, ?4)",
                (&p.team, env.epoch, &env.device, json(&env)?),
            )?;
        }
        Ok(Reply::n(p.envelopes.len() as u64))
    })
}

fn envelopes(ctx: &Ctx<'_>, p: &EnvelopesParams) -> Result<Reply, RpcError> {
    ctx.kernel.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT envelope FROM hosted_envelopes WHERE team = ?1 AND device = ?2 ORDER BY epoch",
        )?;
        let rows = stmt.query_map((&p.team, &p.device), |r| r.get::<_, String>(0))?;
        Ok(Reply::entries(
            rows.map(|r| parse::<Value>(&r?))
                .collect::<Result<_, _>>()?,
        ))
    })
}

fn put_invite(ctx: &Ctx<'_>, p: &PutInviteParams) -> Result<Reply, RpcError> {
    ctx.kernel.write(|w| {
        hosted(w.conn(), &p.team)?;
        w.conn().execute(
            "INSERT INTO hosted_invites (id, team, sealed, expires_ms) VALUES (?1, ?2, ?3, ?4)",
            (&p.id, &p.team, json(&p.sealed)?, p.expires_ms),
        )?;
        Ok(Reply::n(1))
    })
}

/// Hand out a sealed invite once: it is deleted in the same transaction
/// that reads it, used or expired.
fn take_invite(ctx: &Ctx<'_>, parts: &Parts, p: &TakeInviteParams) -> Result<Reply, RpcError> {
    ctx.kernel.write(|w| {
        let row: Option<(String, i64)> = w
            .conn()
            .query_row(
                "SELECT sealed, expires_ms FROM hosted_invites WHERE id = ?1",
                [&p.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        w.conn()
            .execute("DELETE FROM hosted_invites WHERE id = ?1", [&p.id])?;
        match row {
            Some((sealed, expires)) if expires >= parts.clock.now() => {
                Ok(Reply::value(parse(&sealed)?))
            }
            _ => Err(RpcError::not_found(
                "no such invite: it was used, it expired, or it never existed",
            )),
        }
    })
}

/// Register the `team.*` methods a member device calls.
pub fn register(table: &mut MethodTable, parts: &Arc<Parts>) {
    table.add_migrations(MIGRATIONS);
    let p = parts.clone();
    table.add(
        method(
            "team.host",
            "For a team's founder: host its device list here.",
            move |ctx, params: HostParams| host(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    table.add(
        method(
            "team.roster",
            "A hosted team's signed device list.",
            |ctx, p: RosterParams| team_roster(ctx, &p),
        )
        .access(Access::Session),
    );
    let p = parts.clone();
    table.add(
        method(
            "team.append",
            "Add a signed entry to a hosted team's device list.",
            move |ctx, params: AppendParams| append(ctx, &p, &params),
        )
        .access(Access::Session),
    );
    table.add(
        method(
            "team.putEnvelopes",
            "Store team keys sealed to devices.",
            |ctx, p: PutEnvelopesParams| put_envelopes(ctx, &p),
        )
        .access(Access::Session),
    );
    table.add(
        method(
            "team.envelopes",
            "The sealed team keys for one device.",
            |ctx, p: EnvelopesParams| envelopes(ctx, &p),
        )
        .access(Access::Session),
    );
    table.add(
        method(
            "team.putInvite",
            "Store a sealed invite until it is taken or expires.",
            |ctx, p: PutInviteParams| put_invite(ctx, &p),
        )
        .access(Access::Session),
    );
    let p = parts.clone();
    table.add(
        method(
            "team.takeInvite",
            "Hand out a sealed invite, once.",
            move |ctx, params: TakeInviteParams| take_invite(ctx, &p, &params),
        )
        .access(Access::Session),
    );
}
