//! Phase 12 steps 8 and 9 on the server: it names one connected, willing
//! key device to lead each team, by the team's order of preference, and
//! names the next when the lead goes silent.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::core::{Link, Member, connect};
use crate::link::{Hosted, host};
use crate::support::{Server, TeamFixture};

/// A second member device on the hosted team, with its own device token,
/// connected and proved.
async fn second(server: &Server, ships: &mut TeamFixture, a: &mut Hosted) -> (Link, Member) {
    let member = Member::new();
    let roster = a
        .link
        .call("team.roster", json!({ "team": a.team }))
        .await
        .unwrap();
    let chain: Vec<keys::roster::Stored> =
        serde_json::from_value(roster["entries"].clone()).unwrap();
    let head = keys::roster::verify(&chain).unwrap().head;
    let admit = keys::roster::sign(
        &head,
        keys::roster::Body::Admit {
            device: member.keys.public("desk"),
            credential: None,
        },
        &a.member.keys,
    )
    .unwrap();
    a.link
        .call("team.append", json!({ "team": a.team, "entry": admit }))
        .await
        .unwrap();
    let token = ships.admin.approve_device(&ships.id, "desk").await;
    let mut link = connect(&server.running.url(), &token).await.unwrap();
    link.prove(&member).await.unwrap();
    (link, member)
}

/// Every `lead.named` in the team's line, as (device, previous).
async fn namings(link: &mut Link) -> Vec<(Value, Value)> {
    let facts = link
        .call("line.hello", json!({ "after": 0 }))
        .await
        .unwrap();
    facts["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["command"])
        .filter(|c| c["kind"] == "lead.named")
        .map(|c| (c["device"].clone(), c["previous"].clone()))
        .collect()
}

async fn willing(link: &mut Link, team: &str, willing: bool) {
    link.call(
        "presence.willing",
        json!({ "team": team, "willing": willing }),
    )
    .await
    .unwrap();
}

/// Wait until the line's last naming is `device`, keeping `link` talking.
async fn wait_named(link: &mut Link, device: &str) -> Vec<(Value, Value)> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let all = namings(link).await;
        if all.last().is_some_and(|(d, _)| d == device) {
            return all;
        }
        assert!(Instant::now() < deadline, "{device} never named: {all:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn the_preferred_willing_device_is_named() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let (mut b, bm) = second(&server, &mut ships, &mut a).await;
    let unproved = a.link.call(
        "presence.willing",
        json!({ "team": a.team, "willing": true }),
    );
    let refused = unproved.await.unwrap_err();
    assert_eq!(refused["data"]["kind"], "forbidden", "{refused}");
    a.link.prove(&a.member).await.unwrap();
    let elsewhere = a
        .link
        .call(
            "presence.willing",
            json!({ "team": "tm-other", "willing": true }),
        )
        .await
        .unwrap_err();
    assert_eq!(elsewhere["data"]["kind"], "not_found");

    // Bob's device says it is willing first, but Ada's signed in first.
    willing(&mut b, &a.team, true).await;
    assert_eq!(namings(&mut b).await, [(json!(bm.id()), Value::Null)]);
    willing(&mut a.link, &a.team, true).await;
    let all = wait_named(&mut b, &a.member.id()).await;
    assert_eq!(all[1], (json!(a.member.id()), json!(bm.id())));

    // An admin puts the desk first: it leads.
    let desk = server.running.app.accounts.devices_of(&ships.id).unwrap()[1]
        .id
        .clone();
    let page = ships
        .admin
        .post(
            &format!("/teams/{}/devices/lead-first", ships.id),
            &[("device", &desk)],
        )
        .await;
    assert_eq!(page.status, 303, "{}", page.body);
    wait_named(&mut b, &bm.id()).await;
}

#[tokio::test]
async fn an_unwilling_device_is_never_named() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let (mut b, bm) = second(&server, &mut ships, &mut a).await;
    a.link.prove(&a.member).await.unwrap();
    willing(&mut a.link, &a.team, false).await;
    willing(&mut b, &a.team, true).await;
    assert_eq!(namings(&mut b).await, [(json!(bm.id()), Value::Null)]);

    // Bob turns his Overseer off: nobody may lead, and Ada still is not.
    willing(&mut b, &a.team, false).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let all = namings(&mut b).await;
    assert_eq!(
        all,
        [(json!(bm.id()), Value::Null), (Value::Null, json!(bm.id()))]
    );
    assert!(all.iter().all(|(d, _)| *d != json!(a.member.id())));
}

#[tokio::test]
async fn when_the_lead_goes_silent_the_next_willing_device_is_named_once() {
    // Two seconds stand in for the two minutes.
    let server = Server::start_with(|c| c.silence_ms = 2_000).await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let (mut b, bm) = second(&server, &mut ships, &mut a).await;
    a.link.prove(&a.member).await.unwrap();
    willing(&mut a.link, &a.team, true).await;
    willing(&mut b, &a.team, true).await;
    assert_eq!(
        namings(&mut b).await,
        [(json!(a.member.id()), Value::Null)],
        "the earliest signed in leads; the willing desk does not take over"
    );

    // Ada's core goes quiet; Bob's keeps talking.
    let all = wait_named(&mut b, &bm.id()).await;
    assert_eq!(all[1], (json!(bm.id()), json!(a.member.id())));
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        b.call("core.status", json!({})).await.unwrap();
    }
    assert_eq!(namings(&mut b).await.len(), 2, "named once");
    drop(a);
}

#[tokio::test]
async fn a_device_removed_from_the_team_is_no_longer_named() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let (mut b, bm) = second(&server, &mut ships, &mut a).await;
    a.link.prove(&a.member).await.unwrap();
    willing(&mut a.link, &a.team, false).await;
    willing(&mut b, &a.team, true).await;
    wait_named(&mut b, &bm.id()).await;

    // Ada removes Bob's key device; his proved connection stays open.
    let roster = a
        .link
        .call("team.roster", json!({ "team": a.team }))
        .await
        .unwrap();
    let chain: Vec<keys::roster::Stored> =
        serde_json::from_value(roster["entries"].clone()).unwrap();
    let head = keys::roster::verify(&chain).unwrap().head;
    let remove = keys::roster::sign(
        &head,
        keys::roster::Body::Remove { device: bm.id() },
        &a.member.keys,
    )
    .unwrap();
    a.link
        .call("team.append", json!({ "team": a.team, "entry": remove }))
        .await
        .unwrap();

    // The next review names nobody: Bob is off the list, Ada unwilling.
    willing(&mut a.link, &a.team, false).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let all = namings(&mut a.link).await;
        if all.last().is_some_and(|(d, _)| d.is_null()) {
            assert_eq!(all.last().unwrap().1, json!(bm.id()));
            break;
        }
        assert!(Instant::now() < deadline, "bob stays named: {all:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn a_device_that_proves_its_key_is_said_connected_with_it() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let (mut b, bm) = second(&server, &mut ships, &mut a).await;
    // Its first word came before the proof; the line names its key device
    // once it is proved, so teammates see it connected.
    let facts = b.call("line.hello", json!({ "after": 0 })).await.unwrap();
    let connected: Vec<&Value> = facts["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["command"])
        .filter(|c| c["kind"] == "device.connected")
        .collect();
    assert!(
        connected
            .iter()
            .any(|c| c["devices"].as_array().unwrap().contains(&json!(bm.id()))),
        "{connected:?}"
    );
    // And the line says again who was already connected, after its proof,
    // so a device that joined late sees them.
    let last = connected.last().unwrap();
    assert!(
        last["devices"]
            .as_array()
            .unwrap()
            .contains(&json!(a.member.id())),
        "{connected:?}"
    );
}

#[tokio::test]
async fn a_device_that_leaves_is_signed_out_and_named_for_its_teammates() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let (mut b, bm) = second(&server, &mut ships, &mut a).await;
    let left = b.call("device.leave", json!({})).await.unwrap();
    assert_eq!(left["left"], true);
    assert!(b.closed().await, "the leaving connection is closed");
    assert_eq!(
        server
            .running
            .app
            .accounts
            .devices_of(&ships.id)
            .unwrap()
            .len(),
        1,
        "only Ada's device is still signed in"
    );
    let facts = a
        .link
        .call("line.hello", json!({ "after": 0 }))
        .await
        .unwrap();
    let revoked: Vec<&Value> = facts["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["command"])
        .filter(|c| c["kind"] == "device.revoked")
        .collect();
    assert_eq!(revoked.len(), 1, "{revoked:?}");
    assert_eq!(revoked[0]["devices"], json!([bm.id()]));
}
