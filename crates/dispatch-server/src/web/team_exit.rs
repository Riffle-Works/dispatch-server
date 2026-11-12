//! Ways out of a team: a member leaves on their own, an admin hands
//! management to another member, and an admin exports or deletes the team.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use kernel::rpc::RpcError;

use super::pages;
use super::teams::{Fields, admin_of, sync_seats};
use super::{cross_site, signed_in, to_sign_in};
use crate::app::App;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/teams/{id}/leave", post(leave))
        .route("/teams/{id}/admins", post(make_admin))
        .route("/teams/{id}/export", get(export))
        .route("/teams/{id}/delete", post(delete))
}

async fn leave(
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
    match app.leave_team(&id, &user.id) {
        Ok(()) => {
            sync_seats(&app, &id);
            Redirect::to("/").into_response()
        }
        Err(e) => pages::error(Some(&user), &e),
    }
}

async fn make_admin(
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
    match app.accounts.make_admin(&id, &target, &user.id) {
        Ok(()) => Redirect::to(&format!("/teams/{id}")).into_response(),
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
                (header::CONTENT_TYPE, "application/json".to_owned()),
                (
                    header::CONTENT_DISPOSITION,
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
    let team = admin_of(&app, &user, &id).and_then(|team| {
        if f.get("confirm").map(String::as_str) == Some(team.name.as_str()) {
            Ok(team)
        } else {
            Err(RpcError::invalid_params(
                "type the team's name to delete it",
            ))
        }
    });
    let done = match team {
        Ok(team) => app.delete_team(&team.id).await,
        Err(e) => Err(e),
    };
    match done {
        Ok(()) => Redirect::to("/").into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}
