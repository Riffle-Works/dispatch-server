//! A person manages their own account: leaves a team (its seat released),
//! downloads what the server holds about them, deletes the account; and a
//! deleted team's subscription is cancelled before anything is deleted.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dispatch_server::billing::fake::FakeBilling;
use dispatch_server::clock::Clock;
use serde_json::{Value, json};

use crate::billing::webhook;
use crate::support::{Browser, Server};

const START: i64 = 1_800_000_000_000;

/// Someone who signed in as `login` and joined `team` through an invite
/// its admin made.
async fn joined(server: &Server, admin: &mut Browser, team: &str, login: &str) -> Browser {
    let join = admin.invite(team).await;
    let mut someone = server.browser();
    someone.sign_in("github", login, login).await;
    someone.post(&join, &[]).await;
    someone
}

/// A subscription for two seats, as Stripe's webhook reports it.
async fn subscribe(server: &Server, clock: &Clock, team: &str) {
    let paid = json!({ "type": "customer.subscription.created", "data": { "object": {
        "id": "sub_1", "status": "active", "metadata": { "team": team },
        "items": { "data": [{ "id": "si_1", "quantity": 2 }] } } } });
    assert_eq!(webhook(server, clock.now(), &paid).await, 200);
}

/// Call the account API with a device token.
async fn api(server: &Server, method: &str, path: &str, token: &str, body: Value) -> (u16, Value) {
    let req = reqwest::Client::new()
        .request(method.parse().unwrap(), server.url(path))
        .bearer_auth(token);
    let req = if method == "GET" {
        req
    } else {
        req.json(&body)
    };
    let res = req.send().await.unwrap();
    (
        res.status().as_u16(),
        res.json().await.unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_member_leaves_on_their_own_and_their_seat_is_released() {
    let clock = Clock::at(START);
    let fake = Arc::new(FakeBilling::default());
    let server = Server::start_billed(|_| {}, clock.clone(), Some(fake.clone())).await;
    let mut ships = server.team("ada", "Ships").await;
    let mut bob = joined(&server, &mut ships.admin, &ships.id, "bob").await;
    let token = bob.approve_device(&ships.id, "bob-laptop").await;
    subscribe(&server, &clock, &ships.id).await;

    // The only admin is refused, and told what to do instead.
    let refused = ships
        .admin
        .post(&format!("/teams/{}/leave", ships.id), &[])
        .await;
    assert_eq!(refused.status, 409);
    assert!(
        refused.body.contains("only admin") && refused.body.contains("delete the team"),
        "{}",
        refused.body
    );

    let page = bob.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(page.contains("Leave the team"), "{page}");
    let left = bob.post(&format!("/teams/{}/leave", ships.id), &[]).await;
    assert_eq!(left.location.as_deref(), Some("/"));
    let accounts = &server.running.app.accounts;
    assert!(accounts.device_by_token(&token).unwrap().is_none());
    assert_eq!(bob.get(&format!("/teams/{}", ships.id)).await.status, 404);
    for _ in 0..50 {
        if !fake.seats.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(*fake.seats.lock().unwrap(), [("sub_1".to_owned(), 1)]);

    // What Bob downloads says he left, and holds nothing of Ada's.
    let data: Value = serde_json::from_str(&bob.get("/account/export").await.body).unwrap();
    assert_eq!(data["teams"], json!([]));
    assert_eq!(data["devices"][0]["signedOut"], true);
    let facts = data["connectionFacts"].as_array().unwrap();
    assert!(
        facts.iter().any(|f| f["fact"]["kind"] == "member.removed"),
        "{data}"
    );
    let text = data.to_string();
    assert!(
        !text.contains(&token) && !text.contains("\"ada\""),
        "{text}"
    );
}

#[tokio::test]
async fn an_admin_hands_over_and_then_may_leave() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut bob = joined(&server, &mut ships.admin, &ships.id, "bob").await;
    let bob_id = server.running.app.accounts.members(&ships.id).unwrap()[1]
        .user
        .id
        .clone();
    let made = bob
        .post(&format!("/teams/{}/admins", ships.id), &[("user", &bob_id)])
        .await;
    assert_eq!(made.status, 403, "a member cannot make admins");
    let page = ships.admin.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(page.contains("Make admin"), "{page}");
    ships
        .admin
        .post(&format!("/teams/{}/admins", ships.id), &[("user", &bob_id)])
        .await;
    let left = ships
        .admin
        .post(&format!("/teams/{}/leave", ships.id), &[])
        .await;
    assert_eq!(left.location.as_deref(), Some("/"), "{}", left.body);
    assert!(
        bob.get(&format!("/teams/{}", ships.id))
            .await
            .body
            .contains("Make an invite link")
    );
}

#[tokio::test]
async fn the_account_api_leaves_exports_and_deletes_with_a_device_token() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut bob = joined(&server, &mut ships.admin, &ships.id, "bob").await;
    let bob_token = bob.approve_device(&ships.id, "bob-laptop").await;
    let mut cy = joined(&server, &mut ships.admin, &ships.id, "cy").await;
    let cy_token = cy.approve_device(&ships.id, "cy-laptop").await;

    let (status, _) = api(&server, "GET", "/api/account/export", "nonsense", json!({})).await;
    assert_eq!(status, 401);
    let (status, data) = api(&server, "GET", "/api/account/export", &bob_token, json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(data["account"]["handle"], "bob");
    assert_eq!(data["teams"][0]["role"], "member");
    assert!(!data.to_string().contains(&bob_token));

    // Leaving leaves the token's team.
    let (status, left) = api(&server, "POST", "/api/team/leave", &cy_token, json!({})).await;
    assert_eq!((status, &left["left"]), (200, &json!(ships.id)));
    let (status, _) = api(&server, "GET", "/api/account/export", &cy_token, json!({})).await;
    assert_eq!(status, 401, "that token is signed out now");

    // The only admin cannot delete their account; a wrong handle deletes
    // nothing.
    let (status, refused) = api(
        &server,
        "POST",
        "/api/account/delete",
        &ships.token,
        json!({ "confirm": "ada" }),
    )
    .await;
    assert_eq!(status, 409);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Ships"),
        "{refused}"
    );
    let (status, _) = api(
        &server,
        "POST",
        "/api/account/delete",
        &bob_token,
        json!({ "confirm": "ada" }),
    )
    .await;
    assert_eq!(status, 400);
    let (status, deleted) = api(
        &server,
        "POST",
        "/api/account/delete",
        &bob_token,
        json!({ "confirm": "@bob" }),
    )
    .await;
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(deleted["teamsLeft"], json!([ships.id]));
    let (status, _) = api(&server, "GET", "/api/account/export", &bob_token, json!({})).await;
    assert_eq!(status, 401);
    assert!(
        bob.get("/").await.body.contains("Sign in with"),
        "signed out"
    );

    // The same GitHub account signs up afresh, handle and all.
    bob.sign_in("github", "bob", "bob").await;
    let home = bob.get("/").await.body;
    assert!(home.contains("Signed in as <b>@bob</b>"), "{home}");
    assert!(!home.contains("Ships"));
}

#[tokio::test]
async fn deleting_an_account_on_the_website_signs_out_and_leaves_its_teams() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut bob = joined(&server, &mut ships.admin, &ships.id, "bob").await;
    let home = bob.get("/").await.body;
    assert!(home.contains("Download your account data") && home.contains("Delete my account"));
    let wrong = bob.post("/account/delete", &[("confirm", "ada")]).await;
    assert_eq!(wrong.status, 400);
    let done = bob.post("/account/delete", &[("confirm", "bob")]).await;
    assert_eq!(done.location.as_deref(), Some("/"));
    assert!(bob.get("/").await.body.contains("Sign in with"));
    let members = server.running.app.accounts.members(&ships.id).unwrap();
    assert_eq!(members.len(), 1);
    let refused = ships
        .admin
        .post("/account/delete", &[("confirm", "ada")])
        .await;
    assert_eq!(refused.status, 409, "{}", refused.body);
}

#[tokio::test]
async fn deleting_a_team_cancels_its_subscription_before_anything_is_deleted() {
    let clock = Clock::at(START);
    let fake = Arc::new(FakeBilling::default());
    let server = Server::start_billed(|_| {}, clock.clone(), Some(fake.clone())).await;
    let mut ships = server.team("ada", "Ships").await;
    subscribe(&server, &clock, &ships.id).await;
    let dir = server.data.path().join("teams").join(&ships.id);
    crate::core::connect(&server.running.url(), &ships.token)
        .await
        .unwrap();
    assert!(dir.exists());

    // Stripe does not answer: nothing is deleted.
    fake.refuse_cancel.store(true, Ordering::SeqCst);
    let delete = format!("/teams/{}/delete", ships.id);
    let refused = ships.admin.post(&delete, &[("confirm", "Ships")]).await;
    assert_eq!(refused.status, 503);
    assert!(
        refused.body.contains("nothing was deleted"),
        "{}",
        refused.body
    );
    let accounts = &server.running.app.accounts;
    assert!(accounts.team(&ships.id).unwrap().is_some());
    assert!(accounts.device_by_token(&ships.token).unwrap().is_some());
    assert_eq!(accounts.billing(&ships.id).unwrap().status, "active");
    assert!(dir.exists());

    // Stripe answers: cancelled once, then the team is gone.
    fake.refuse_cancel.store(false, Ordering::SeqCst);
    let done = ships.admin.post(&delete, &[("confirm", "Ships")]).await;
    assert_eq!(done.location.as_deref(), Some("/"), "{}", done.body);
    assert_eq!(*fake.canceled.lock().unwrap(), ["sub_1".to_owned()]);
    assert!(accounts.team(&ships.id).unwrap().is_none());
    assert!(!dir.exists());

    // A team that never subscribed is deleted without asking Stripe.
    let mut boats = server.team("bo", "Boats").await;
    let done = boats
        .admin
        .post(
            &format!("/teams/{}/delete", boats.id),
            &[("confirm", "Boats")],
        )
        .await;
    assert_eq!(done.location.as_deref(), Some("/"));
    assert_eq!(fake.canceled.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_sign_in_page_links_the_terms_and_the_privacy_policy() {
    let server = Server::start().await;
    let mut someone = server.browser();
    let page = someone.get("/").await.body;
    assert!(
        page.contains("By signing in you accept the <a href=\"/terms\">terms of service</a>")
            && page.contains("<a href=\"/privacy\">privacy policy</a>"),
        "{page}"
    );
    let terms = someone.get("/terms").await;
    assert_eq!(terms.status, 200);
    assert!(
        terms
            .body
            .contains("Terms of service for the hosted Dispatch team server")
    );
    let privacy = someone.get("/privacy").await;
    assert_eq!(privacy.status, 200);
    assert!(privacy.body.contains("How long we keep each thing"));
}

#[tokio::test]
async fn the_hourly_sweep_deletes_expired_sessions_and_codes() {
    let clock = Clock::at(START);
    let server = Server::start_full(|_| {}, clock.clone()).await;
    let ships = server.team("ada", "Ships").await;
    reqwest::Client::new()
        .post(server.url("/api/device/code"))
        .json(&json!({ "client": "never-approved" }))
        .send()
        .await
        .unwrap();
    let rows = |sql: &str| -> i64 {
        let db = rusqlite::Connection::open(server.data.path().join("accounts.db")).unwrap();
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    assert_eq!(rows("SELECT count(*) FROM web_sessions"), 1);
    assert_eq!(rows("SELECT count(*) FROM device_codes"), 2);

    clock.advance(31 * 86_400_000);
    dispatch_server::sweep::round(&server.running.app, true);
    assert_eq!(rows("SELECT count(*) FROM web_sessions"), 0);
    assert_eq!(rows("SELECT count(*) FROM device_codes"), 0);
    assert!(
        server
            .running
            .app
            .accounts
            .device_by_token(&ships.token)
            .unwrap()
            .is_some(),
        "devices are not swept"
    );
    assert_eq!(rows("SELECT count(*) FROM invites"), 0);
    assert_eq!(rows("SELECT count(*) FROM users"), 1);
}
