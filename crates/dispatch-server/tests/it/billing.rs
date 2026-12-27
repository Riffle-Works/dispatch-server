//! Step 11: seats are counted from members; a team past its paid seats is
//! told, then paused for new content after the grace, and nothing is
//! deleted. Payment comes through Stripe (a fake here) and its signed
//! webhooks.

use std::sync::Arc;

use dispatch_server::billing::fake::{FakeBilling, SECRET};
use dispatch_server::billing::standing::GRACE_MS;
use dispatch_server::billing::webhook::sign;
use dispatch_server::clock::Clock;
use serde_json::json;

use crate::link::host;
use crate::support::Server;

const START: i64 = 1_800_000_000_000;

pub async fn webhook(server: &Server, now_ms: i64, event: &serde_json::Value) -> u16 {
    let body = event.to_string();
    let t = now_ms / 1000;
    reqwest::Client::new()
        .post(server.url("/stripe/webhook"))
        .header(
            "stripe-signature",
            format!("t={t},v1={}", sign(SECRET, t, body.as_bytes())),
        )
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
async fn a_team_past_its_paid_seats_is_told_and_nothing_is_deleted() {
    let clock = Clock::at(START);
    let fake = Arc::new(FakeBilling::default());
    let server =
        Server::start_billed(|c| c.free_seats = 1, clock.clone(), Some(fake.clone())).await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let page = ships.admin.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(page.contains("1 of 1 free seats used"), "{page}");

    // Bob joins: two members, one seat. The team is told; writes go on.
    let join = ships.admin.invite(&ships.id).await;
    let mut bob = server.browser();
    bob.sign_in("github", "bob", "bob").await;
    bob.post(&join, &[]).await;
    let page = bob.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(page.contains("past what it pays for"), "{page}");
    let standing = a.link.call("server.standing", json!({})).await.unwrap();
    assert_eq!(standing["state"], "notice", "{standing}");
    let first = a.member.seal(&a.key, &a.team, &a.project, "c1", b"x");
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": first }),
        )
        .await
        .unwrap();

    // Past the grace: reads and export work, new content waits; nothing is
    // deleted.
    clock.advance(GRACE_MS + 1);
    let second = a.member.seal(&a.key, &a.team, &a.project, "c2", b"y");
    let paused = a
        .link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": second }),
        )
        .await
        .unwrap_err();
    assert_eq!(paused["data"]["kind"], "forbidden", "{paused}");
    assert!(
        paused["message"]
            .as_str()
            .unwrap()
            .contains("nothing was deleted")
    );
    let run = json!({ "changes": [{ "project": a.project, "sealed": second }] });
    let paused = a.link.call("sealed.submitMany", run).await.unwrap_err();
    assert_eq!(paused["data"]["kind"], "forbidden", "{paused}");
    let hello = a
        .link
        .call("sealed.hello", json!({ "project": a.project, "after": 0 }))
        .await
        .unwrap();
    assert_eq!(hello["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        ships
            .admin
            .get(&format!("/teams/{}/export", ships.id))
            .await
            .status,
        200
    );
    assert!(server.all_bytes().contains(&a.project));

    // The admin pays for two seats; Stripe's signed webhooks say so.
    let checkout = ships
        .admin
        .post(&format!("/teams/{}/billing/checkout", ships.id), &[])
        .await;
    assert!(checkout.location.unwrap().ends_with("seats=2"));
    let now = clock.now();
    let paid = json!({ "type": "customer.subscription.created", "data": { "object": {
        "id": "sub_1", "status": "active", "metadata": { "team": ships.id },
        "items": { "data": [{ "id": "si_1", "quantity": 2 }] } } } });
    let forged = reqwest::Client::new()
        .post(server.url("/stripe/webhook"))
        .header("stripe-signature", format!("t={},v1=00", now / 1000))
        .body(paid.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 400, "an unsigned webhook changes nothing");
    assert_eq!(webhook(&server, now, &paid).await, 200);
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": second }),
        )
        .await
        .unwrap();

    // Seats follow members: Bob leaves, the team is back within its one free
    // seat, and the subscription drops to none.
    let bob_id = server.running.app.accounts.members(&ships.id).unwrap()[1]
        .user
        .id
        .clone();
    ships
        .admin
        .post(&format!("/teams/{}/remove", ships.id), &[("user", &bob_id)])
        .await;
    for _ in 0..50 {
        if !fake.seats.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(*fake.seats.lock().unwrap(), [("sub_1".to_owned(), 0)]);
}

#[tokio::test]
async fn a_team_within_the_free_size_is_not_offered_or_sent_to_checkout() {
    let fake = Arc::new(FakeBilling::default());
    let server = Server::start_billed(|c| c.free_seats = 1, Clock::at(START), Some(fake)).await;
    let mut ships = server.team("ada", "Ships").await;
    let team = format!("/teams/{}", ships.id);
    let checkout = format!("{team}/billing/checkout");

    let page = ships.admin.get(&team).await.body;
    assert!(page.contains("1 of 1 free seats used"), "{page}");
    assert!(!page.contains("Pay per seat"), "{page}");
    let refused = ships.admin.post(&checkout, &[]).await;
    assert_eq!(refused.status, 409);
    assert_eq!(refused.location, None);

    // Bob makes it two: now it is asked to pay, for both, under the terms.
    let join = ships.admin.invite(&ships.id).await;
    let mut bob = server.browser();
    bob.sign_in("github", "bob", "bob").await;
    bob.post(&join, &[]).await;
    let page = ships.admin.get(&team).await.body;
    assert!(page.contains("Pay per seat"), "{page}");
    assert!(
        page.contains("By subscribing you accept the <a href=\"/terms\">terms of service</a>"),
        "{page}"
    );
    let sent = ships.admin.post(&checkout, &[]).await;
    assert!(sent.location.unwrap().ends_with("seats=2"));
}

#[tokio::test]
async fn a_team_that_shrinks_to_the_free_size_and_grows_again_keeps_its_subscription() {
    let clock = Clock::at(START);
    let fake = Arc::new(FakeBilling::default());
    let server =
        Server::start_billed(|c| c.free_seats = 1, clock.clone(), Some(fake.clone())).await;
    let mut ships = server.team("ada", "Ships").await;
    // Stripe says the team stands at no seats, its subscription still live.
    let none = json!({ "type": "customer.subscription.updated", "data": { "object": {
        "id": "sub_1", "status": "active", "metadata": { "team": ships.id },
        "items": { "data": [{ "id": "si_1", "quantity": 0 }] } } } });
    assert_eq!(webhook(&server, clock.now(), &none).await, 200);
    let page = ships.admin.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(page.contains("1 of 1 free seats used"), "{page}");
    assert!(!page.contains("past what it pays for"), "{page}");

    // Bob joins: the same subscription is charged for both members.
    let join = ships.admin.invite(&ships.id).await;
    let mut bob = server.browser();
    bob.sign_in("github", "bob", "bob").await;
    bob.post(&join, &[]).await;
    for _ in 0..50 {
        if !fake.seats.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(*fake.seats.lock().unwrap(), [("sub_1".to_owned(), 2)]);
    assert!(fake.canceled.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_self_hosted_server_has_no_seat_limit() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut admin = ships.admin;
    for i in 0..5 {
        let join = admin.invite(&ships.id).await;
        let mut someone = server.browser();
        someone
            .sign_in("github", &format!("u{i}"), &format!("u{i}"))
            .await;
        someone.post(&join, &[]).await;
    }
    let page = admin.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(
        page.contains("self-hosted: no billing and no seat limit"),
        "{page}"
    );
    assert!(!page.contains("past what it pays for"));
}
