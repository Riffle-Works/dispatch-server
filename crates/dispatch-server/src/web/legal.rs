//! The terms of service and the privacy policy, served as they are written
//! in `docs/legal/`, so the page and the document cannot drift apart.

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use super::pages::{self, esc};
use super::signed_in;
use crate::app::App;

const TERMS: &str = include_str!("../../../../docs/legal/terms.md");
const PRIVACY: &str = include_str!("../../../../docs/legal/privacy.md");

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/terms", get(terms))
        .route("/privacy", get(privacy))
}

/// The line on the sign-in page that says what signing in accepts.
pub const ACCEPT: &str = "<p>By signing in you accept the <a href=\"/terms\">terms of \
service</a> and the <a href=\"/privacy\">privacy policy</a>.</p>";

fn show(app: &App, headers: &HeaderMap, title: &str, text: &str) -> Response {
    let user = signed_in(app, headers);
    let body = format!("<pre class=\"doc\">{}</pre>", esc(text));
    pages::page(user.as_ref(), title, &body).into_response()
}

async fn terms(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    show(&app, &headers, "Terms of service", TERMS)
}

async fn privacy(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    show(&app, &headers, "Privacy policy", PRIVACY)
}
