//! The link: the WebSocket a core's `link` reaches its team's home over.
//!
//! A core presents its device token as `Authorization: Bearer <token>` when
//! it opens `/link`. The token names one device of one team; the connection
//! is bound to that team's home for its whole life and can name nothing
//! else. Each text frame is one JSON-RPC message, the same messages the
//! core's pipe carries one per line. TLS is terminated in front of the
//! server (the hosting edge, or a proxy when self-hosting).

pub mod bucket;
mod conn;
pub mod prove;

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::app::App;
use crate::log::{Field, line};

/// The largest message a core may send, in bytes. A sealed change is a
/// small JSON value; a sealed snapshot of a large board is the biggest.
pub const MAX_MESSAGE: usize = 8 << 20;

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/link", get(upgrade))
}

/// The bearer token in a request, if any.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

async fn upgrade(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let device = match bearer(&headers).map(|t| app.accounts.device_by_token(t)) {
        Some(Ok(Some(device))) => device,
        Some(Ok(None)) | None => {
            line("link.refused", &[("why", Field::Word("token"))]);
            return (StatusCode::UNAUTHORIZED, "sign this core in again").into_response();
        }
        Some(Err(_)) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Ok(home) = app.homes.get(&device.team) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    line(
        "link.open",
        &[
            ("team", Field::Word(&device.team)),
            ("device", Field::Word(&device.id)),
        ],
    );
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| conn::serve(app, device, home, socket))
}
