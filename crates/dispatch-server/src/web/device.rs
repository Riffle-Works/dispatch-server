//! Device sign-in: the core's JSON API (`/api/device/code`,
//! `/api/device/token`) and the page where its person approves the code.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kernel::rpc::RpcError;
use serde::Deserialize;
use serde_json::json;

use super::pages::{self, esc};
use super::{cross_site, signed_in, to_sign_in};
use crate::accounts::{Claim, CodeInvite};
use crate::app::App;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/device/code", post(code))
        .route("/api/device/token", post(token))
        .route("/device", get(page).post(decide))
}

#[derive(Deserialize)]
struct CodeRequest {
    client: Option<String>,
    /// The id of the team invite the core is joining with, if it is.
    invite: Option<String>,
}

async fn code(State(app): State<Arc<App>>, Json(req): Json<CodeRequest>) -> Response {
    let client = req.client.unwrap_or_else(|| "a core".into());
    match app
        .accounts
        .start_device_code_for(&client, req.invite.as_deref())
    {
        Ok(code) => Json(json!({
            "deviceCode": code.device_code,
            "userCode": code.user_code,
            "verificationUri": format!("{}/device", app.config.public_url),
            "expiresIn": code.expires_in_s,
            "interval": 2,
        }))
        .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenRequest {
    device_code: String,
}

async fn token(State(app): State<Arc<App>>, Json(req): Json<TokenRequest>) -> Response {
    let answer = match app.accounts.claim_code(&req.device_code) {
        Ok(Claim::Pending) => json!({ "status": "pending" }),
        Ok(Claim::Denied) => json!({ "status": "denied" }),
        Ok(Claim::Expired) => json!({ "status": "expired" }),
        Ok(Claim::Ok { token, device }) => json!({
            "status": "ok",
            "token": token,
            "device": device.id,
            "team": device.team,
        }),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    Json(answer).into_response()
}

/// Where signing in sends the person back to: this page, with its code.
fn back_here(code: &str) -> Response {
    if code.is_empty() {
        to_sign_in("/device")
    } else {
        to_sign_in(&format!("/device?code={}", crate::auth::encode(code)))
    }
}

const APPROVED: &str = "Approved. Go back to Dispatch - it finishes by itself.";
const WARNING: &str = "Approve only a code you just saw on your own machine.";

fn code_field(code: &str) -> String {
    format!(
        "<p>Code: <input name=\"code\" value=\"{}\" required autocomplete=\"off\"></p>",
        esc(code)
    )
}

fn decide_buttons(approve: &str) -> String {
    format!(
        "<p><button name=\"action\" value=\"approve\">{}</button> \
         <button name=\"action\" value=\"deny\">Deny</button></p>",
        esc(approve)
    )
}

async fn page(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let code = q.get("code").map_or("", String::as_str);
    let Some(user) = signed_in(&app, &headers) else {
        return back_here(code);
    };
    let invite = if code.is_empty() {
        Ok(CodeInvite::None)
    } else {
        app.accounts.code_invite(code)
    };
    let teams = match (invite, app.accounts.teams_of(&user.id)) {
        (Ok(invite), Ok(teams)) => (invite, teams),
        (Err(e), _) | (_, Err(e)) => return pages::error(Some(&user), &e),
    };
    let (title, body) = match teams {
        (CodeInvite::Gone, _) => {
            return pages::message(
                Some(&user),
                StatusCode::OK,
                "Invite expired",
                "This invite was used, has expired, or was made by someone who can't add people \
                 to the team. Ask a team admin for a new one, \
                 then join again from Dispatch.",
            );
        }
        (CodeInvite::Team(team), _) => (
            format!("Join {}", team.name),
            format!(
                "<p>Dispatch on your machine is joining <b>{}</b>. {WARNING}</p>\
                 <form method=\"post\" action=\"/device\">{}{}</form>",
                esc(&team.name),
                code_field(code),
                decide_buttons(&format!("Join {}", team.name))
            ),
        ),
        (CodeInvite::None, teams) if teams.is_empty() => {
            let who = user.name.as_deref().unwrap_or(&user.login);
            (
                "Create your team".to_owned(),
                format!(
                    "<p>Name your team; you can rename it later. {WARNING}</p>\
                     <form method=\"post\" action=\"/device\">{}<p>Team name: <input \
                     name=\"name\" value=\"{}\" required maxlength=\"80\"></p><p><button \
                     name=\"action\" value=\"create\">Create team and approve</button></p></form>",
                    code_field(code),
                    esc(&format!("{who}'s team"))
                ),
            )
        }
        (CodeInvite::None, teams) if teams.len() == 1 => (
            "Approve a device".to_owned(),
            format!(
                "<p>Sign this device in to <b>{}</b>. {WARNING}</p>\
                 <form method=\"post\" action=\"/device\">{}<input type=\"hidden\" \
                 name=\"team\" value=\"{}\">{}</form>",
                esc(&teams[0].0.name),
                code_field(code),
                esc(&teams[0].0.id),
                decide_buttons("Approve")
            ),
        ),
        (CodeInvite::None, teams) => {
            let options = teams.iter().fold(String::new(), |mut out, (t, _)| {
                let _ = write!(
                    out,
                    "<option value=\"{}\">{}</option>",
                    esc(&t.id),
                    esc(&t.name)
                );
                out
            });
            (
                "Approve a device".to_owned(),
                format!(
                    "<p>Type the code your core printed. {WARNING}</p><form method=\"post\" \
                     action=\"/device\">{}<p>Team: <select name=\"team\">{options}</select></p>\
                     {}</form>",
                    code_field(code),
                    decide_buttons("Approve")
                ),
            )
        }
    };
    pages::page(Some(&user), &title, &body).into_response()
}

async fn decide(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let code = f.get("code").map_or("", String::as_str);
    let Some(user) = signed_in(&app, &headers) else {
        return back_here(code);
    };
    let action = f.get("action").map_or("approve", String::as_str);
    if action == "deny" {
        return match app.accounts.deny_code(code) {
            Ok(()) => pages::message(
                Some(&user),
                StatusCode::OK,
                "Device",
                "Denied. That core gets no token.",
            ),
            Err(e) => pages::error(Some(&user), &e),
        };
    }
    // A code that came with an invite goes to the invite's team, whatever
    // the form names; one without picks among the person's own teams.
    let outcome = match app.accounts.code_invite(code) {
        Err(e) => Err(e),
        Ok(CodeInvite::Gone) => Err(RpcError::not_found(
            "this invite was already used or has expired; ask for a new one",
        )),
        Ok(CodeInvite::Team(_)) => app
            .accounts
            .approve_invited_code(code, &user.id)
            .map(|team| team.id),
        Ok(CodeInvite::None) if action == "create" => app
            .accounts
            .approve_code_with_new_team(code, &user.id, f.get("name").map_or("", String::as_str))
            .map(|team| team.id),
        Ok(CodeInvite::None) => {
            // With one team there is nothing to pick.
            let team = match f.get("team").filter(|t| !t.is_empty()) {
                Some(team) => Ok(team.clone()),
                None => app
                    .accounts
                    .teams_of(&user.id)
                    .and_then(|teams| match &teams[..] {
                        [(team, _)] => Ok(team.id.clone()),
                        _ => Err(RpcError::invalid_params(
                            "pick the team to sign this device in to",
                        )),
                    }),
            };
            team.and_then(|team| {
                app.accounts
                    .approve_code(code, &user.id, &team)
                    .map(|()| team)
            })
        }
    };
    match outcome {
        Ok(team) => {
            super::teams::sync_seats(&app, &team);
            pages::message(Some(&user), StatusCode::OK, "Device", APPROVED)
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}
