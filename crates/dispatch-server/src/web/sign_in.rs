//! Signing in and out, and linking a second way to sign in.
//!
//! The flow: `/auth/<provider>` sets a short-lived cookie holding a random
//! state, a PKCE verifier and where to go next, and sends the browser to the
//! provider. The callback checks the state, asks the provider who it is, and
//! signs in. Only "Also sign in with" (`?link=1`) links the identity to the
//! account already signed in; any other sign-in while someone is signed in
//! switches to whoever just signed in, so a second person on the same browser
//! never lands in (or adds their sign-in to) the first one's account.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};

use super::pages::{self, esc};
use super::{SESSION_COOKIE, cookie, cross_site, local_next, set_cookie, signed_in};
use crate::accounts::{Identity, User, new_secret};
use crate::app::App;
use crate::auth::challenge_of;

const FLOW_COOKIE: &str = "ds_oauth";

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/", get(home))
        .route("/auth/dev", get(dev))
        .route("/auth/logout", post(logout))
        .route("/auth/{provider}", get(start))
        .route("/auth/{provider}/callback", get(callback))
}

fn redirect_uri(app: &App, provider: &str) -> String {
    format!("{}/auth/{provider}/callback", app.config.public_url)
}

async fn start(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(provider) = app.providers.get(&name) else {
        return pages::message(
            None,
            StatusCode::NOT_FOUND,
            "Sign-in is not set up",
            "This server offers no such way to sign in.",
        );
    };
    let state = new_secret();
    let verifier = new_secret();
    let next = local_next(q.get("next"));
    let url = provider.authorize_url(&state, &challenge_of(&verifier), &redirect_uri(&app, &name));
    let tag = if linking(&q) {
        format!("{name}+link")
    } else {
        name.clone()
    };
    let flow = format!("{tag}.{state}.{verifier}.{}", crate::auth::encode(&next));
    let mut res = Redirect::to(&url).into_response();
    res.headers_mut().append(
        header::SET_COOKIE,
        set_cookie(&app, FLOW_COOKIE, &flow, 600),
    );
    res
}

/// Whether a sign-in asks to add this way of signing in to the account
/// already signed in (`?link=1`, from "Also sign in with").
fn linking(q: &HashMap<String, String>) -> bool {
    q.get("link").is_some_and(|v| v == "1")
}

/// A started sign-in, read back from its cookie.
struct Flow {
    state: String,
    verifier: String,
    next: String,
    link: bool,
}

/// The flow cookie's parts, when it is for `provider`.
fn flow(headers: &HeaderMap, provider: &str) -> Option<Flow> {
    let value = cookie(headers, FLOW_COOKIE)?;
    let mut parts = value.splitn(4, '.');
    let (tag, state, verifier, next) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let (name, link) = match tag.strip_suffix("+link") {
        Some(name) => (name, true),
        None => (tag, false),
    };
    (name == provider).then(|| Flow {
        state: state.to_owned(),
        verifier: verifier.to_owned(),
        next: percent_decode(next),
        link,
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn callback(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(provider) = app.providers.get(&name).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(Flow {
        state,
        verifier,
        next,
        link,
    }) = flow(&headers, &name)
    else {
        return pages::message(
            None,
            StatusCode::BAD_REQUEST,
            "Sign-in expired",
            "Start again from the sign-in page.",
        );
    };
    let (Some(code), Some(got)) = (q.get("code"), q.get("state")) else {
        return pages::message(
            None,
            StatusCode::BAD_REQUEST,
            "Sign-in cancelled",
            "No code came back.",
        );
    };
    if *got != state {
        return pages::message(
            None,
            StatusCode::BAD_REQUEST,
            "Sign-in refused",
            "The sign-in state did not match.",
        );
    }
    let Ok(identity) = provider
        .identify(code, &verifier, &redirect_uri(&app, &name))
        .await
    else {
        return pages::message(
            None,
            StatusCode::BAD_GATEWAY,
            "Sign-in failed",
            "The provider did not say who signed in. Try again.",
        );
    };
    let mut res = finish(&app, &headers, &identity, &next, link);
    res.headers_mut()
        .append(header::SET_COOKIE, set_cookie(&app, FLOW_COOKIE, "", 0));
    res
}

/// Sign in, or with `link` add the identity to the account signed in. A
/// sign-in without `link` while someone else is signed in ends their
/// session here first.
fn finish(app: &App, headers: &HeaderMap, identity: &Identity, next: &str, link: bool) -> Response {
    if let Some(user) = signed_in(app, headers) {
        if link {
            return match app.accounts.link(&user.id, identity) {
                Ok(()) => Redirect::to(next).into_response(),
                Err(e) => pages::error(Some(&user), &e),
            };
        }
        if app.accounts.holder_of(identity).ok().flatten().as_deref() == Some(user.id.as_str()) {
            return Redirect::to(next).into_response();
        }
        if let Some(value) = cookie(headers, SESSION_COOKIE) {
            let _ = app.accounts.end_web_session(&value);
        }
    }
    let result = app
        .accounts
        .sign_in(identity)
        .and_then(|user| Ok((app.accounts.start_web_session(&user.id)?, user)));
    match result {
        Ok((session, _)) => {
            let mut res = Redirect::to(next).into_response();
            res.headers_mut().append(
                header::SET_COOKIE,
                set_cookie(app, SESSION_COOKIE, &session, 30 * 86_400),
            );
            res
        }
        Err(e) => pages::error(None, &e),
    }
}

/// The dev sign-in: `?login=ada`. Only when the server was started with it
/// and is not reached over https.
async fn dev(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !app.config.dev_login {
        return StatusCode::NOT_FOUND.into_response();
    }
    let login = q.get("login").map_or("dev", String::as_str);
    let identity = Identity {
        provider: "dev".into(),
        subject: login.to_owned(),
        login: login.to_owned(),
        name: None,
    };
    finish(
        &app,
        &headers,
        &identity,
        &local_next(q.get("next")),
        linking(&q),
    )
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    if let Some(value) = cookie(&headers, SESSION_COOKIE) {
        let _ = app.accounts.end_web_session(&value);
    }
    let mut res = Redirect::to("/").into_response();
    res.headers_mut()
        .append(header::SET_COOKIE, set_cookie(&app, SESSION_COOKIE, "", 0));
    res
}

fn sign_in_links(app: &App, next: &str) -> String {
    let mut out = String::from("<p>");
    for p in app.providers.all() {
        let _ = write!(
            out,
            "<a href=\"/auth/{}?next={}\">Sign in with {}</a><br>",
            p.name(),
            esc(&crate::auth::encode(next)),
            esc(p.label())
        );
    }
    if app.config.dev_login {
        let _ = write!(
            out,
            "<form method=\"get\" action=\"/auth/dev\"><input type=\"hidden\" name=\"next\" \
             value=\"{}\">Dev sign-in as <input name=\"login\" required> <button>Sign in</button>\
             </form>",
            esc(next)
        );
    }
    if out == "<p>" {
        out.push_str("This server has no sign-in configured yet.");
    }
    out.push_str("</p>");
    out
}

async fn home(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let next = local_next(q.get("next"));
    let Some(user) = signed_in(&app, &headers) else {
        let body = format!(
            "<p>Dispatch keeps your team's board in step across everyone's machines. This \
             server lines up and stores what your cores share, sealed with a key it never \
             has.</p>{}{}",
            sign_in_links(&app, &next),
            super::legal::ACCEPT
        );
        return pages::page(None, "Sign in", &body).into_response();
    };
    if next != "/" {
        return Redirect::to(&next).into_response();
    }
    match home_body(&app, &user) {
        Ok(body) => pages::page(Some(&user), "Your teams", &body).into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}

fn home_body(app: &App, user: &User) -> Result<String, kernel::rpc::RpcError> {
    let mut body = String::from("<ul>");
    for (team, role) in app.accounts.teams_of(&user.id)? {
        let _ = write!(
            body,
            "<li><a href=\"/teams/{}\">{}</a> ({})</li>",
            esc(&team.id),
            esc(&team.name),
            role.as_str()
        );
    }
    body.push_str(
        "</ul><form method=\"post\" action=\"/teams\">New team: <input name=\"name\" required \
         maxlength=\"80\"> <button>Create</button></form>",
    );
    let linked = app.accounts.providers_of(&user.id)?;
    let _ = write!(
        body,
        "<h2>Sign-in methods</h2><p>{}</p>",
        esc(&linked.join(", "))
    );
    for p in app
        .providers
        .all()
        .filter(|p| !linked.iter().any(|l| l == p.name()))
    {
        let _ = write!(
            body,
            "<p><a href=\"/auth/{}?link=1\">Also sign in with {}</a></p>",
            p.name(),
            esc(p.label())
        );
    }
    body.push_str("<p><a href=\"/device\">Approve a device</a></p>");
    body.push_str(&super::account::section(user));
    Ok(body)
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_decoding_undoes_encoding() {
        let next = "/join/a b?x=1";
        assert_eq!(super::percent_decode(&crate::auth::encode(next)), next);
    }
}
