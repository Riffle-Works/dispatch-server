//! Setting up a team: create it, see who is in it and which devices are
//! signed in, invite, remove, and join through an invite link.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use kernel::rpc::RpcError;

use super::pages::{self, button, esc};
use super::{cross_site, signed_in, to_sign_in};
use crate::accounts::{Role, Team, User};
use crate::app::App;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/teams", post(create))
        .route("/teams/{id}", get(show))
        .route("/teams/{id}/invites", post(invite))
        .route("/teams/{id}/remove", post(remove))
        .route("/teams/{id}/devices/revoke", post(revoke))
        .route("/teams/{id}/export", get(export))
        .route("/teams/{id}/delete", post(delete))
        .route("/join/{token}", get(join_page).post(join))
}

type Fields = Form<HashMap<String, String>>;

/// The signed-in person and the team, when they are in it.
fn member_of(app: &App, user: &User, team: &str) -> Result<(Team, Role), RpcError> {
    let role = app
        .accounts
        .role(team, &user.id)?
        .ok_or_else(|| RpcError::not_found("no such team of yours"))?;
    let team = app
        .accounts
        .team(team)?
        .ok_or_else(|| RpcError::not_found("no such team of yours"))?;
    Ok((team, role))
}

fn admin_of(app: &App, user: &User, team: &str) -> Result<Team, RpcError> {
    match member_of(app, user, team)? {
        (team, Role::Admin) => Ok(team),
        _ => Err(RpcError::new(
            kernel::rpc::ErrorKind::Forbidden,
            "only a team's admins may do that",
        )),
    }
}

async fn create(State(app): State<Arc<App>>, headers: HeaderMap, Form(f): Fields) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in("/");
    };
    let name = f.get("name").map_or("", String::as_str);
    match app.accounts.create_team(name, &user.id) {
        Ok(team) => {
            sync_seats(&app, &team.id);
            Redirect::to(&format!("/teams/{}", team.id)).into_response()
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}

/// How to link a core to this team, as commands to paste.
pub fn link_steps(app: &App, team: &Team) -> String {
    let url = &app.config.public_url;
    let token = format!("$HOME/.config/dispatch-server/{}.token", team.id);
    format!(
        "<h2>Link a core</h2><ol><li>Sign the core in (you approve a code on this site):<br>\
         <span class=\"code\">dispatch-server login --server {url} --token-file {token}</span></li>\
         <li>Add this server as a machine:<br><span class=\"code\">dispatch-core machine add \
         {name} --command dispatch-server --command bridge --command --server --command {url} \
         --command --token-file --command {token}</span></li><li>The first person founds the \
         team's keys: <span class=\"code\">dispatch-core team found --machine {name} --name \
         &lt;you&gt;</span>. Everyone else runs the <span class=\"code\">dispatch-core team \
         join</span> link a teammate's core made for them. That link holds the key; this \
         server never sees it.</li></ol>",
        url = esc(url),
        token = esc(&token),
        name = esc(&crate::accounts::handle_of(&team.name)),
    )
}

fn team_body(app: &App, user: &User, team: &Team, role: Role) -> Result<String, RpcError> {
    let admin = role == Role::Admin;
    let path = format!("/teams/{}", team.id);
    let mut body = crate::web::billing_notice(app, team);
    body.push_str("<h2>Members</h2><table>");
    for m in app.accounts.members(&team.id)? {
        let remove = if admin && m.user.id != user.id {
            button(&format!("{path}/remove"), "Remove", &[("user", &m.user.id)])
        } else {
            String::new()
        };
        let _ = write!(
            body,
            "<tr><td>@{}</td><td>{}</td><td>{remove}</td></tr>",
            esc(&m.user.login),
            m.role.as_str()
        );
    }
    body.push_str("</table><h2>Devices</h2><table>");
    for d in app.accounts.devices_of(&team.id)? {
        let mine = d.user == user.id;
        let revoke = if mine || admin {
            button(
                &format!("{path}/devices/revoke"),
                "Sign out",
                &[("device", &d.id)],
            )
        } else {
            String::new()
        };
        let first = if admin {
            button(
                &format!("{path}/devices/lead-first"),
                "Lead first",
                &[("device", &d.id)],
            )
        } else {
            String::new()
        };
        let _ = write!(
            body,
            "<tr><td>{}</td><td>{}</td><td>{revoke}{first}</td></tr>",
            esc(&d.client),
            if mine { "yours" } else { "" }
        );
    }
    body.push_str(
        "</table><p>The lead's Overseer acts for the whole team. It is the first connected \
         device willing to lead: the one an admin last put first, then the next, then the \
         earliest signed in.</p>",
    );
    if admin {
        let _ = write!(
            body,
            "<h2>Invite</h2><p>{}</p>",
            button(&format!("{path}/invites"), "Make an invite link", &[])
        );
        body.push_str(&crate::web::billing_section(app, team));
        let _ = write!(
            body,
            "<h2>Your data</h2><p><a href=\"{path}/export\">Export the team's sealed data</a> \
             (a file another server can import; it stays sealed).</p><form method=\"post\" \
             action=\"{path}/delete\">Delete the team and everything it stored here: type its \
             name <input name=\"confirm\" required> <button>Delete</button></form>",
            path = esc(&path)
        );
    }
    body.push_str(&link_steps(app, team));
    Ok(body)
}

async fn show(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    match member_of(&app, &user, &id)
        .and_then(|(team, role)| Ok((team_body(&app, &user, &team, role)?, team)))
    {
        Ok((body, team)) => pages::page(Some(&user), &team.name, &body).into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}

async fn invite(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    let made = admin_of(&app, &user, &id).and_then(|team| {
        Ok((
            app.accounts
                .create_invite(&team.id, &user.id, Role::Member)?,
            team,
        ))
    });
    match made {
        Ok((token, team)) => {
            let link = format!("{}/join/{token}", app.config.public_url);
            let body = format!(
                "<p>Send this link to one person. It works once, for seven days:</p>\
                 <p class=\"code\">{}</p><p>It lets them into the team on this server. To \
                 read the team's board they also need a <span class=\"code\">dispatch-core \
                 team invite</span> link from your core, which carries the key.</p>\
                 <p><a href=\"/teams/{}\">Back to {}</a></p>",
                esc(&link),
                esc(&team.id),
                esc(&team.name)
            );
            pages::page(Some(&user), "Invite link", &body).into_response()
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}

async fn remove(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(f): Fields,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    let target = f.get("user").cloned().unwrap_or_default();
    let done = admin_of(&app, &user, &id).and_then(|team| app.remove_member(&team.id, &target));
    match done {
        Ok(()) => {
            sync_seats(&app, &id);
            Redirect::to(&format!("/teams/{id}")).into_response()
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}

/// Bring the subscription's seats to the member count, in the background.
fn sync_seats(app: &Arc<App>, team: &str) {
    let (app, team) = (app.clone(), team.to_owned());
    tokio::spawn(async move {
        if app.sync_seats(&team).await.is_err() {
            crate::log::line(
                "billing.seats_failed",
                &[("team", crate::log::Field::Word(&team))],
            );
        }
    });
}

async fn revoke(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(f): Fields,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    let device = f.get("device").cloned().unwrap_or_default();
    match app.revoke_device(&id, &device, &user.id) {
        Ok(()) => Redirect::to(&format!("/teams/{id}")).into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}

async fn join_page(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    let user = signed_in(&app, &headers);
    let team = match app.accounts.invite_team(&token) {
        Ok(Some(team)) => team,
        Ok(None) => {
            return pages::error(
                user.as_ref(),
                &RpcError::not_found("This invite was used, has expired, or never existed."),
            );
        }
        Err(e) => return pages::error(user.as_ref(), &e),
    };
    let here = format!("/join/{token}");
    let body = match &user {
        None => format!(
            "<p>You are invited to <b>{}</b>. Sign in first; your invite waits.</p>\
             <p><a href=\"/?next={}\">Sign in</a></p>",
            esc(&team.name),
            esc(&crate::auth::encode(&here))
        ),
        Some(_) => format!(
            "<p>You are invited to <b>{}</b>.</p><p>{}</p>",
            esc(&team.name),
            button(&here, "Join the team", &[])
        ),
    };
    pages::page(user.as_ref(), &format!("Join {}", team.name), &body).into_response()
}

async fn join(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/join/{token}"));
    };
    match app.accounts.accept_invite(&token, &user.id) {
        Ok(team) => {
            sync_seats(&app, &team.id);
            Redirect::to(&format!("/teams/{}", team.id)).into_response()
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}

async fn export(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    match admin_of(&app, &user, &id).and_then(|team| app.export_team(&team.id)) {
        Ok(bundle) => (
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    "application/json".to_owned(),
                ),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{id}.json\""),
                ),
            ],
            bundle.to_string(),
        )
            .into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}

async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(f): Fields,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    let done = admin_of(&app, &user, &id).and_then(|team| {
        if f.get("confirm").map(String::as_str) != Some(team.name.as_str()) {
            return Err(RpcError::invalid_params(
                "type the team's name to delete it",
            ));
        }
        app.delete_team(&team.id)
    });
    match done {
        Ok(()) => Redirect::to("/").into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}
