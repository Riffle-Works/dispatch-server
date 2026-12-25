//! Paying: the billing part of a team's page, the way to Stripe's Checkout
//! and portal, and Stripe's webhook.

use std::fmt::Write as _;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;

use super::pages::{self, button, esc};
use super::{cross_site, signed_in, to_sign_in};
use crate::accounts::{Role, Team};
use crate::app::App;
use crate::billing::{Standing, billed_seats, webhook};
use crate::log::{Field, line};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/teams/{id}/billing/checkout", post(checkout))
        .route("/teams/{id}/billing/portal", post(portal))
        .route("/stripe/webhook", post(stripe_webhook))
}

/// What every member of a team is told about its standing, if anything.
pub fn notice(app: &App, team: &Team) -> String {
    match app.standing(&team.id) {
        Ok(Standing::Notice {
            why,
            paused_from_ms,
            ..
        }) => format!(
            "<p class=\"note\">This team is past what it pays for ({}). From {} its cores can \
             read and export but not add to the board until an admin pays. Nothing is \
             deleted.</p>",
            esc(&why),
            esc(&date(paused_from_ms))
        ),
        Ok(Standing::Paused { why, .. }) => format!(
            "<p class=\"note\">This team's hosted service is paused ({}). Its cores can read \
             and export but not add to the board until an admin pays. Nothing was \
             deleted.</p>",
            esc(&why)
        ),
        _ => String::new(),
    }
}

/// A date as `YYYY-MM-DD` (UTC), from milliseconds since the epoch.
fn date(ms: i64) -> String {
    // Days to a civil date: Howard Hinnant's algorithm.
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The line on a team's page that says what paying accepts.
const ACCEPT: &str = "<p>By subscribing you accept the <a href=\"/terms\">terms of \
service</a>.</p>";

/// The billing part of a team's page, for its admins. A team within the free
/// size is told it is free and is not offered a way to pay.
pub fn section(app: &App, team: &Team) -> String {
    let mut out = String::from("<h2>Billing</h2>");
    if app.billing.is_none() {
        out.push_str("<p>This server is self-hosted: no billing and no seat limit.</p>");
        return out;
    }
    let path = format!("/teams/{}/billing", team.id);
    let free = app.config.free_seats;
    let mut owes_nothing = false;
    if let Ok(
        Standing::Ok { members, seats }
        | Standing::Notice { members, seats, .. }
        | Standing::Paused { members, seats, .. },
    ) = app.standing(&team.id)
    {
        owes_nothing = billed_seats(members, free) == 0;
        let _ = if owes_nothing {
            write!(out, "<p>{members} of {free} free seats used.</p>")
        } else {
            write!(out, "<p>{members} members, {seats} paid seats.</p>")
        };
    }
    let record = app.accounts.billing(&team.id).unwrap_or_default();
    if record.customer.is_some() {
        out.push_str(&button(&format!("{path}/portal"), "Manage payment", &[]));
    }
    if !owes_nothing && (record.subscription.is_none() || record.status == "canceled") {
        out.push_str(ACCEPT);
        out.push_str(&button(&format!("{path}/checkout"), "Pay per seat", &[]));
    }
    out
}

fn admin(app: &App, headers: &HeaderMap, id: &str) -> Result<Team, Box<Response>> {
    if let Some(refused) = cross_site(app, headers) {
        return Err(Box::new(refused));
    }
    let Some(user) = signed_in(app, headers) else {
        return Err(Box::new(to_sign_in(&format!("/teams/{id}"))));
    };
    match (app.accounts.role(id, &user.id), app.accounts.team(id)) {
        (Ok(Some(Role::Admin)), Ok(Some(team))) => Ok(team),
        _ => Err(Box::new(pages::message(
            Some(&user),
            StatusCode::NOT_FOUND,
            "Not found",
            "No such team of yours, or you are not its admin.",
        ))),
    }
}

async fn checkout(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let team = match admin(&app, &headers, &id) {
        Ok(team) => team,
        Err(res) => return *res,
    };
    let Some(billing) = &app.billing else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let members = app.accounts.members(&team.id).map_or(1, |m| m.len());
    let members = u32::try_from(members).unwrap_or(u32::MAX);
    let seats = billed_seats(members, app.config.free_seats);
    if seats == 0 {
        return pages::message(
            None,
            StatusCode::CONFLICT,
            "Payment",
            "This team is within the free size, so there is nothing to pay for.",
        );
    }
    let back = format!("{}/teams/{}", app.config.public_url, team.id);
    let terms = format!("{}/terms", app.config.public_url);
    match billing.checkout(&team.id, seats, &back, &terms).await {
        Ok(url) => Redirect::to(&url).into_response(),
        Err(_) => pages::message(
            None,
            StatusCode::BAD_GATEWAY,
            "Payment",
            "Stripe did not answer. Try again.",
        ),
    }
}

async fn portal(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let team = match admin(&app, &headers, &id) {
        Ok(team) => team,
        Err(res) => return *res,
    };
    let (Some(billing), Ok(record)) = (&app.billing, app.accounts.billing(&team.id)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(customer) = record.customer else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let back = format!("{}/teams/{}", app.config.public_url, team.id);
    match billing.portal(&customer, &back).await {
        Ok(url) => Redirect::to(&url).into_response(),
        Err(_) => pages::message(
            None,
            StatusCode::BAD_GATEWAY,
            "Payment",
            "Stripe did not answer. Try again.",
        ),
    }
}

async fn stripe_webhook(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(billing) = &app.billing else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let header = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let now_s = app.clock.now() / 1000;
    let Ok(event) = webhook::verify(billing.webhook_secret(), header, &body, now_s) else {
        line("stripe.refused", &[("why", Field::Word("signature"))]);
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Some(change) = webhook::change(&event) {
        if app.accounts.apply_billing(&change).is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        line(
            "stripe.applied",
            &[("type", Field::Word(event["type"].as_str().unwrap_or("")))],
        );
    }
    StatusCode::OK.into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_read_as_days() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(1_767_225_600_000), "2026-01-01");
    }
}
