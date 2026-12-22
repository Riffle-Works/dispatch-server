//! Step 10: each request is bound to one team's home by its sign-in; a team
//! is exported and deleted whole.

use serde_json::{Value, json};

use crate::core::connect;
use crate::link::host;
use crate::support::Server;

#[tokio::test]
async fn no_request_however_built_returns_another_teams_rows() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let boats = server.team("bob", "Boats").await;
    let mut a = host(&server, &ships).await;
    let mut b = host(&server, &boats).await;
    let sealed_a = a.member.seal(&a.key, &a.team, &a.project, "c1", b"a");
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": sealed_a }),
        )
        .await
        .unwrap();
    a.link
        .call("runlog.append", json!({ "run": "r-a", "sealed": sealed_a }))
        .await
        .unwrap();
    a.link
        .call(
            "team.putInvite",
            json!({ "team": a.team, "id": "inv-a", "sealed": {}, "expiresMs": i64::MAX }),
        )
        .await
        .unwrap();

    // Boats' device names Ships' every id, in every method it can call.
    let device_a = a.member.id();
    let probes: Vec<(&str, Value)> = vec![
        ("team.roster", json!({ "team": a.team })),
        (
            "team.envelopes",
            json!({ "team": a.team, "device": device_a }),
        ),
        ("team.append", json!({ "team": a.team, "entry": {} })),
        (
            "team.putEnvelopes",
            json!({ "team": a.team, "envelopes": [] }),
        ),
        (
            "team.putInvite",
            json!({ "team": a.team, "id": "x", "sealed": {}, "expiresMs": 1 }),
        ),
        ("team.takeInvite", json!({ "id": "inv-a" })),
        ("team.host", json!({ "founding": a.member.found(&a.team) })),
        ("sealed.create", json!({ "team": a.team })),
        ("sealed.list", json!({ "team": a.team })),
        (
            "sealed.putAbout",
            json!({ "project": a.project, "sealed": sealed_a }),
        ),
        ("sealed.hello", json!({ "project": a.project, "after": 0 })),
        (
            "sealed.submit",
            json!({ "project": a.project, "sealed": sealed_a }),
        ),
        (
            "sealed.putSnapshot",
            json!({ "project": a.project, "n": 1, "sealed": sealed_a }),
        ),
        ("runlog.read", json!({ "run": "r-a", "after": 0 })),
        ("runlog.append", json!({ "run": "r-a", "sealed": sealed_a })),
        ("line.hello", json!({ "after": 0 })),
    ];
    for (method, params) in probes {
        let answer = b.link.call(method, params).await;
        let text = format!("{answer:?}");
        assert!(
            !text.contains(&a.project) && !text.contains(&device_a) && !text.contains(&a.team)
                || matches!(&answer, Err(e) if e["data"]["kind"] != "ok"),
            "{method} leaked: {text}"
        );
        if let Ok(result) = &answer {
            let empty = result["entries"]
                .as_array()
                .is_none_or(|e| e.iter().all(|x| !x.to_string().contains(&device_a)));
            assert!(empty, "{method} returned Ships' rows: {result}");
        }
    }
    // Ships' invite is still there for Ships.
    assert!(
        a.link
            .call("team.takeInvite", json!({ "id": "inv-a" }))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_team_is_exported_and_deleted_whole() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let sealed = a.member.seal(&a.key, &a.team, &a.project, "c1", b"a");
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": sealed }),
        )
        .await
        .unwrap();
    let export = ships
        .admin
        .get(&format!("/teams/{}/export", ships.id))
        .await;
    assert_eq!(export.status, 200);
    let bundle: Value = serde_json::from_str(&export.body).unwrap();
    assert_eq!(bundle["team"]["name"], "Ships");
    assert_eq!(bundle["logs"][&a.project][0]["command"], sealed);

    let refused = ships
        .admin
        .post(
            &format!("/teams/{}/delete", ships.id),
            &[("confirm", "nope")],
        )
        .await;
    assert_eq!(refused.status, 400);
    ships
        .admin
        .post(
            &format!("/teams/{}/delete", ships.id),
            &[("confirm", "Ships")],
        )
        .await;
    assert!(!server.data.path().join("teams").join(&ships.id).exists());
    assert!(
        server
            .running
            .app
            .accounts
            .team(&ships.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        connect(&server.running.url(), &ships.token).await.err(),
        Some(401)
    );
}
