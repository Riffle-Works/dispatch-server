//! A team admin's order of preference for the team's lead: putting one
//! device first.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;

use super::pages;
use super::{cross_site, signed_in, to_sign_in};
use crate::app::App;

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/teams/{id}/devices/lead-first", post(lead_first))
}

async fn lead_first(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    if let Some(refused) = cross_site(&app, &headers) {
        return refused;
    }
    let Some(user) = signed_in(&app, &headers) else {
        return to_sign_in(&format!("/teams/{id}"));
    };
    let device = f.get("device").cloned().unwrap_or_default();
    match app.accounts.prefer_lead(&id, &device, &user.id) {
        Ok(()) => Redirect::to(&format!("/teams/{id}")).into_response(),
        Err(e) => pages::error(Some(&user), &e),
    }
}
