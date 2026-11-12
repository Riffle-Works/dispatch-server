//! The website and the device sign-in API.

mod account;
mod account_api;
mod billing;
mod device;
mod lead;
mod legal;
pub mod pages;
mod sign_in;
mod team_exit;
mod teams;

use std::sync::Arc;

use axum::Router;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};

use crate::accounts::User;
use crate::app::App;

/// The browser session's cookie.
pub const SESSION_COOKIE: &str = "ds_session";

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .merge(sign_in::routes())
        .merge(teams::routes())
        .merge(team_exit::routes())
        .merge(account::routes())
        .merge(account_api::routes())
        .merge(legal::routes())
        .merge(lead::routes())
        .merge(device::routes())
        .merge(billing::routes())
}

/// A cookie's value from the request.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_owned())
}

/// A `Set-Cookie` value: `HttpOnly`, `SameSite=Lax`, `Secure` over https.
pub fn set_cookie(app: &App, name: &str, value: &str, max_age_s: i64) -> HeaderValue {
    let secure = if app.secure() { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_s}{secure}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// The signed-in person, if any.
pub fn signed_in(app: &App, headers: &HeaderMap) -> Option<User> {
    let value = cookie(headers, SESSION_COOKIE)?;
    app.accounts.web_session_user(&value).ok().flatten()
}

/// A local path to go to next; anything else becomes `/`.
pub fn local_next(next: Option<&String>) -> String {
    match next {
        Some(n) if n.starts_with('/') && !n.starts_with("//") && !n.contains('\\') => n.clone(),
        _ => "/".into(),
    }
}

/// The refusal for a form posted from another site, if it was. Cookies are SameSite=Lax, so a
/// cross-site post carries no session anyway; this checks the origin too.
pub fn cross_site(app: &App, headers: &HeaderMap) -> Option<Response> {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    let ok = match origin {
        Some(o) => o == app.config.public_url || o == "null" && site != Some("cross-site"),
        None => site != Some("cross-site"),
    };
    (!ok).then(|| (StatusCode::FORBIDDEN, "cross-site form refused").into_response())
}

/// Send the browser to sign in, then back to `next`.
pub fn to_sign_in(next: &str) -> Response {
    Redirect::to(&format!("/?next={}", crate::auth::encode(next))).into_response()
}

pub use billing::{notice as billing_notice, section as billing_section};
