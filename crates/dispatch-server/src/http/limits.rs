//! Limits on HTTP requests: how big a body may be, how often one address
//! may knock on the sign-in and device endpoints, and the request log.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::App;
use crate::link::bucket::Bucket;
use crate::log::{Field, line};

/// The largest form or JSON body the website and device API take.
pub const MAX_BODY: usize = 1 << 20;

/// Per-address buckets for the endpoints worth guessing at.
#[derive(Debug, Default)]
pub struct Knocks {
    buckets: Mutex<HashMap<IpAddr, Bucket>>,
}

impl Knocks {
    /// Take one request for `ip` at `now`; false when it is over its rate
    /// (10 a second, 60 at once). Past 10,000 addresses every bucket starts
    /// over, so the map cannot grow without end.
    pub fn take(&self, ip: IpAddr, now: i64) -> bool {
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if buckets.len() > 10_000 {
            buckets.clear();
        }
        buckets
            .entry(ip)
            .or_insert_with(|| Bucket::new(10, 60, now))
            .take(now)
    }
}

/// Whether a path is one an attacker might hammer: sign-in, device codes,
/// invites and the webhook.
fn guarded(path: &str) -> bool {
    ["/auth/", "/api/device/", "/join/", "/device", "/stripe/"]
        .iter()
        .any(|p| path.starts_with(p))
}

/// The caller's address: the peer, or the proxy's `X-Forwarded-For` when
/// the server is told to trust its proxy.
fn caller(app: &App, req: &Request) -> Option<IpAddr> {
    if app.config.trust_proxy
        && let Some(ip) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next_back())
            .and_then(|v| v.trim().parse().ok())
    {
        return Some(ip);
    }
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
}

/// Rate-limit the guarded paths, and log every request: its method, its
/// path (an invite's token cut off; never the query), status and time.
pub async fn guard(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let started = app.clock.now();
    let method = req.method().as_str().to_owned();
    let path = crate::log::path(req.uri().path());
    let limited = guarded(req.uri().path())
        && caller(&app, &req).is_some_and(|ip| !app.knocks.take(ip, started));
    let res = if limited {
        (StatusCode::TOO_MANY_REQUESTS, "slow down").into_response()
    } else {
        next.run(req).await
    };
    line(
        "http",
        &[
            ("method", Field::Word(&method)),
            ("path", Field::Word(&path)),
            ("status", Field::Num(i64::from(res.status().as_u16()))),
            ("ms", Field::Num(app.clock.now() - started)),
        ],
    );
    res
}
