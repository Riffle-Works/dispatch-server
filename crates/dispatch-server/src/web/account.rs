//! A person's own account on the website: download what the server holds
//! about them, or delete the account.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use kernel::rpc::RpcError;

use super::pages::{self, esc};
use super::teams::sync_seats;
use super::{SESSION_COOKIE, cross_site, set_cookie, signed_in, to_sign_in};
use crate::accounts::User;
use crate::app::App;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/account/export", get(export))
        .route("/account/delete", post(delete))
}

/// The account part of the home page.
pub fn section(user: &User) -> String {
    format!(
        "<h2>Your account</h2><p><a href=\"/account/export\">Download your account data</a> \
         (JSON: your account, teams, devices and the connection facts about them).</p>\
         <form method=\"post\" action=\"/account/delete\">Delete your account: you leave every \
         team, your devices are signed out and your handle is freed. Type your handle \
         <input name=\"confirm\" required placeholder=\"{}\"> <button>Delete my account</button>\
         </form>",
        esc(&user.login)
    )
}

/// The account data as a file to save.
pub fn download(data: &serde_json::Value) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"dispatch-account.json\"",
            ),
        ],
        data.to_string(),
    )
        .into_response()
}

async fn export(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in("/");
    };
    match app.account_export(&user.id) {
        Ok(data) => download(&data),
        Err(e) => pages::error(Some(&user), &e),
    }
}

/// Delete the account once the person typed its handle; the teams it left
/// have their seats brought down.
pub fn delete_confirmed(
    app: &Arc<App>,
    user: &User,
    confirm: &str,
) -> Result<Vec<String>, RpcError> {
    if confirm.trim().trim_start_matches('@') != user.login {
        return Err(RpcError::invalid_params(
            "type your handle to delete your account",
        ));
    }
    let left = app.delete_account(&user.id)?;
    for team in &left {
        sync_seats(app, team);
    }
    Ok(left)
}

async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in("/");
    };
    let confirm = f.get("confirm").map_or("", String::as_str);
    match delete_confirmed(&app, &user, confirm) {
        Ok(_) => {
            let mut res = Redirect::to("/").into_response();
            res.headers_mut()
                .append(header::SET_COOKIE, set_cookie(&app, SESSION_COOKIE, "", 0));
            res
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}
