//! Steps 4–6: the link checks the device token, binds a connection to its
//! team, and lines sealed changes up for every core of the team.

use keys::seal::TeamKey;
use serde_json::json;

use crate::core::{Link, Member, connect, key_team};
use crate::support::{Server, TeamFixture};

/// A team's key team hosted on the server with one sealed project.
pub struct Hosted {
    pub link: Link,
    pub member: Member,
    pub key: TeamKey,
    pub team: String,
    pub project: String,
}

pub async fn host(server: &Server, fixture: &TeamFixture) -> Hosted {
    let mut link = connect(&server.running.url(), &fixture.token)
        .await
        .unwrap();
    let member = Member::new();
    let team = key_team();
    let hosted = link
        .call("team.host", json!({ "founding": member.found(&team) }))
        .await
        .unwrap();
    assert_eq!(hosted["value"], team);
    let project = link
        .call("sealed.create", json!({ "team": team }))
        .await
        .unwrap()["value"]
        .as_str()
        .unwrap()
        .to_owned();
    Hosted {
        link,
        member,
        key: TeamKey::generate(),
        team,
        project,
    }
}

#[tokio::test]
async fn a_core_with_a_revoked_token_cannot_connect() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    assert_eq!(
        connect(&server.running.url(), "not-a-token").await.err(),
        Some(401)
    );
    let mut link = connect(&server.running.url(), &ships.token).await.unwrap();
    let status = link.call("core.status", json!({})).await.unwrap();
    assert_eq!(status["name"], "dispatch-server");
    let whoami = link.call("machine.whoami", json!({})).await.unwrap();
    assert_eq!(whoami["id"], server.running.app.server_id);

    let device = server.running.app.accounts.devices_of(&ships.id).unwrap()[0]
        .id
        .clone();
    ships
        .admin
        .post(
            &format!("/teams/{}/devices/revoke", ships.id),
            &[("device", &device)],
        )
        .await;
    assert!(link.closed().await, "a live connection is closed at once");
    assert_eq!(
        connect(&server.running.url(), &ships.token).await.err(),
        Some(401)
    );
}

#[tokio::test]
async fn a_core_from_another_team_cannot_reach_this_teams_line() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let boats = server.team("bob", "Boats").await;
    let mut a = host(&server, &ships).await;
    let sealed = a.member.seal(&a.key, &a.team, &a.project, "c1", b"hello");
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": sealed }),
        )
        .await
        .unwrap();

    let mut b = connect(&server.running.url(), &boats.token).await.unwrap();
    for (method, params) in [
        ("team.roster", json!({ "team": a.team })),
        ("sealed.hello", json!({ "project": a.project, "after": 0 })),
        (
            "sealed.submit",
            json!({ "project": a.project, "sealed": sealed }),
        ),
        ("sealed.create", json!({ "team": a.team })),
    ] {
        let err = b.call(method, params).await.unwrap_err();
        assert_eq!(err["data"]["kind"], "not_found", "{method}: {err}");
    }
    let line = b.call("line.hello", json!({ "after": 0 })).await.unwrap();
    let text = line.to_string();
    let ada_device = &server.running.app.accounts.devices_of(&ships.id).unwrap()[0].id;
    assert!(!text.contains(ada_device.as_str()), "{text}");
    let unknown = b.call("core.stop", json!({})).await.unwrap_err();
    assert_eq!(unknown["data"]["kind"], "method_not_found");
}

#[tokio::test]
async fn two_cores_of_one_team_get_the_same_line_through_the_server() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    // A second device of the team joins the list (signed by the founder,
    // as an invite credential or approval would have it).
    let second = Member::new();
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
            device: second.keys.public("second"),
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
    let mut b = connect(&server.running.url(), &token).await.unwrap();

    for i in 0..5 {
        let from_a = a
            .member
            .seal(&a.key, &a.team, &a.project, &format!("a{i}"), b"x");
        let from_b = second.seal(&a.key, &a.team, &a.project, &format!("b{i}"), b"y");
        let (ra, rb) = tokio::join!(
            a.link.call(
                "sealed.submit",
                json!({ "project": a.project, "sealed": from_a })
            ),
            b.call(
                "sealed.submit",
                json!({ "project": a.project, "sealed": from_b })
            ),
        );
        ra.unwrap();
        rb.unwrap();
    }
    // A resent change is lined up once.
    let again = a.member.seal(&a.key, &a.team, &a.project, "a0", b"x");
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": again }),
        )
        .await
        .unwrap();
    let hello = json!({ "project": a.project, "after": 0 });
    let seen_a = a.link.call("sealed.hello", hello.clone()).await.unwrap();
    let seen_b = b.call("sealed.hello", hello).await.unwrap();
    assert_eq!(seen_a["entries"], seen_b["entries"]);
    let numbers: Vec<u64> = seen_a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["n"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, (1..=10).collect::<Vec<_>>());
    // Each device was told as the line moved.
    b.call("core.status", json!({})).await.unwrap();
    assert!(
        b.notices.iter().any(|n| n["method"] == "sealed.lined"),
        "{:?}",
        b.notices
    );
}
