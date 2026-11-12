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
use serde::Deserialize;
use serde_json::json;

use super::pages::{self, esc};
use super::{cross_site, signed_in, to_sign_in};
use crate::accounts::Claim;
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
}

async fn code(State(app): State<Arc<App>>, Json(req): Json<CodeRequest>) -> Response {
    let client = req.client.unwrap_or_else(|| "a core".into());
    match app.accounts.start_device_code(&client) {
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

async fn page(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in("/device");
    };
    let teams = match app.accounts.teams_of(&user.id) {
        Ok(teams) => teams,
        Err(e) => return pages::error(Some(&user), &e),
    };
    if teams.is_empty() {
        return pages::message(
            Some(&user),
            StatusCode::OK,
            "Approve a device",
            "Join or create a team first; a device signs in to one team.",
        );
    }
    let options = teams.iter().fold(String::new(), |mut out, (t, _)| {
        let _ = write!(
            out,
            "<option value=\"{}\">{}</option>",
            esc(&t.id),
            esc(&t.name)
        );
        out
    });
    let code = q.get("code").map_or("", String::as_str);
    let body = format!(
        "<p>Type the code your core printed. Approve only a code you just saw on your own \
         machine.</p><form method=\"post\" action=\"/device\"><p>Code: <input name=\"code\" \
         value=\"{}\" required autocomplete=\"off\"></p><p>Team: <select name=\"team\">{options}\
         </select></p><p><button name=\"action\" value=\"approve\">Approve</button> \
         <button name=\"action\" value=\"deny\">Deny</button></p></form>",
        esc(code)
    );
    pages::page(Some(&user), "Approve a device", &body).into_response()
}

async fn decide(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in("/device");
    };
    let code = f.get("code").map_or("", String::as_str);
    let team = f.get("team").map_or("", String::as_str);
    let outcome = if f.get("action").map(String::as_str) == Some("deny") {
        app.accounts
            .deny_code(code)
            .map(|()| "Denied. That core gets no token.")
    } else {
        app.accounts
            .approve_code(code, &user.id, team)
            .map(|()| "Approved. Your core finishes signing in by itself.")
    };
    match outcome {
        Ok(text) => pages::message(Some(&user), StatusCode::OK, "Device", text),
        Err(e) => pages::error(Some(&user), &e),
    }
}
