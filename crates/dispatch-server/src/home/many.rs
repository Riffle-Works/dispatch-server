//! `sealed.submitMany`: a run of sealed changes in one call, so a core that
//! was offline does not pay a round trip for each. Every change goes through
//! `sealed.submit`'s own checks in turn, and the run stops at the first that
//! fails, so no change overtakes one sent before it. The ones before it stay.
//! Request and answer are dispatch-core's (`links/batch.rs` there).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel::methods::{Access, Ctx, MethodTable, method};
use kernel::rpc::RpcError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Parts;
use super::sealed::{announce, line_up};
use super::store::Reply;

pub const SUBMIT_MANY: &str = "sealed.submitMany";

/// How long one call works before it answers with what it has done. A core
/// waits 30 seconds for an answer, then sends the whole run again.
const WORK: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ManyParams {
    /// The changes in order, each as `sealed.submit` takes it.
    changes: Vec<Value>,
}

/// What was done with a run of changes.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Many {
    /// `sealed.submit`'s answer for each change taken, from the first on.
    /// Fewer than were sent when the call ran long: send the rest again.
    results: Vec<Reply>,
    /// Why the change after those failed, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

fn submit_many(ctx: &Ctx<'_>, parts: &Parts, p: ManyParams) -> Many {
    let started = Instant::now();
    let mut results = Vec::new();
    let mut error = None;
    let mut lined = BTreeMap::new();
    for change in p.changes {
        let done = serde_json::from_value(change)
            .map_err(|e| RpcError::invalid_params(format!("sealed.submit: {e}")))
            .and_then(|one| Ok((line_up(ctx, parts, &one)?, one.project)));
        match done {
            Ok((n, project)) => {
                lined.insert(project, n);
                results.push(Reply::n(n));
            }
            Err(e) => {
                error = Some(e.to_json());
                break;
            }
        }
        if started.elapsed() >= WORK {
            break;
        }
    }
    // Once per project: a notice for each change could push others, such as
    // a sign-out, out of the hub's queue for a slow connection.
    for (project, n) in lined {
        announce(parts, &project, n);
    }
    Many { results, error }
}

pub fn register(table: &mut MethodTable, parts: &Arc<Parts>) {
    let p = parts.clone();
    table.add(
        method(
            SUBMIT_MANY,
            "Line up several sealed changes, in order. Stops at the first that fails.",
            move |ctx, params: ManyParams| Ok(submit_many(ctx, &p, params)),
        )
        .access(Access::Session),
    );
}
