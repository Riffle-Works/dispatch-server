//! The account API a core, the CLI or the app calls with a device token
//! (`Authorization: Bearer <token>`): leave the token's team, delete the
//! account, download the account's data. A token names one device of one
//! team, so leaving leaves that team and no other.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kernel::rpc::RpcError;
use serde::Deserialize;
use serde_json::json;

use super::account::{delete_confirmed, download};
use super::pages::status_of;
use super::teams::sync_seats;
use crate::accounts::{Device, User};
use crate::app::App;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/team/leave", post(leave))
        .route("/api/account/delete", post(delete))
        .route("/api/account/export", get(export))
}

/// An error as JSON: `{"error": {"kind", "message"}}`.
fn refused(err: &RpcError) -> Response {
    let status = status_of(err);
    let message = if status == StatusCode::INTERNAL_SERVER_ERROR {
        "something went wrong on the server"
    } else {
        err.message.as_str()
    };
    (
        status,
        Json(json!({ "error": { "kind": err.kind.as_str(), "message": message } })),
    )
        .into_response()
}

/// The device a request's token signs in as, and its person.
fn caller(app: &App, headers: &HeaderMap) -> Result<(Device, User), Box<Response>> {
    let unsigned = || {
        Box::new(
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": { "kind": "forbidden",
                                        "message": "sign this device in again" } })),
            )
                .into_response(),
        )
    };
    let token = crate::link::bearer(headers).ok_or_else(unsigned)?;
    let device = match app.accounts.device_by_token(token) {
        Ok(Some(device)) => device,
        Ok(None) => return Err(unsigned()),
        Err(e) => return Err(Box::new(refused(&e))),
    };
    match app.accounts.user(&device.user) {
        Ok(Some(user)) => Ok((device, user)),
        Ok(None) => Err(unsigned()),
        Err(e) => Err(Box::new(refused(&e))),
    }
}

async fn leave(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let (device, user) = match caller(&app, &headers) {
        Ok(found) => found,
        Err(res) => return *res,
    };
    match app.leave_team(&device.team, &user.id) {
        Ok(()) => {
            sync_seats(&app, &device.team);
            Json(json!({ "left": device.team })).into_response()
        }
        Err(e) => refused(&e),
    }
}

#[derive(Deserialize)]
struct DeleteRequest {
    /// The account's handle, typed to confirm.
    confirm: String,
}

async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(req): Json<DeleteRequest>,
) -> Response {
    let (_, user) = match caller(&app, &headers) {
        Ok(found) => found,
        Err(res) => return *res,
    };
    match delete_confirmed(&app, &user, &req.confirm) {
        Ok(left) => Json(json!({ "deleted": user.login, "teamsLeft": left })).into_response(),
        Err(e) => refused(&e),
    }
}

async fn export(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let (_, user) = match caller(&app, &headers) {
        Ok(found) => found,
        Err(res) => return *res,
    };
    match app.account_export(&user.id) {
        Ok(data) => download(&data),
        Err(e) => refused(&e),
    }
}
