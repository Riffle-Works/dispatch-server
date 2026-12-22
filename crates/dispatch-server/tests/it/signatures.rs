//! The server checks who signed what it stores, without opening it: a
//! sealed change or snapshot must be signed by a device on the team's
//! verified list, and a key device is bound to the account device whose
//! connection proved it holds that key.

use keys::seal::{Header, seal};
use serde_json::{Value, json};

use crate::core::{Member, connect};
use crate::link::host;
use crate::support::Server;

fn kind(err: &Value) -> &str {
    err["data"]["kind"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn a_change_or_snapshot_not_signed_by_a_member_is_refused() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let mallory = Member::new();

    // Mallory, not on the list, signs as herself.
    let own = mallory.seal(&a.key, &a.team, &a.project, "m1", b"x");
    let err = a
        .link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": own }),
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&err), "forbidden", "{err}");

    // Mallory names the founder as the sender.
    let header = Header {
        team: a.team.clone(),
        project: a.project.clone(),
        device: mallory.id(),
        epoch: 0,
        outer: a.key.outer_id("m2"),
    };
    let mut forged = seal(&a.key, header, b"x", &mallory.keys).unwrap();
    forged.header.device = a.member.id();
    for (method, params) in [
        (
            "sealed.submit",
            json!({ "project": a.project, "sealed": forged }),
        ),
        ("runlog.append", json!({ "run": "r", "sealed": forged })),
    ] {
        let err = a.link.call(method, params).await.unwrap_err();
        assert_eq!(kind(&err), "forbidden", "{method}: {err}");
    }
    let snap = mallory.seal_snapshot(&a.key, &a.team, &a.project, 0, b"x");
    let err = a
        .link
        .call(
            "sealed.putSnapshot",
            json!({ "project": a.project, "n": 0, "sealed": snap }),
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&err), "forbidden", "{err}");

    // A member's snapshot cannot claim a place the log has not reached.
    let ahead = a.member.seal_snapshot(&a.key, &a.team, &a.project, 5, b"x");
    let err = a
        .link
        .call(
            "sealed.putSnapshot",
            json!({ "project": a.project, "n": 5, "sealed": ahead }),
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&err), "invalid_params", "{err}");
    let fine = a.member.seal_snapshot(&a.key, &a.team, &a.project, 0, b"x");
    a.link
        .call(
            "sealed.putSnapshot",
            json!({ "project": a.project, "n": 0, "sealed": fine }),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_projects_description_is_kept_only_from_a_member() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let about = |by: &Member, outer: &str| {
        let header = Header {
            team: a.team.clone(),
            project: a.project.clone(),
            device: by.id(),
            epoch: 0,
            outer: outer.into(),
        };
        seal(&a.key, header, b"{}", &by.keys).unwrap()
    };
    let (own, forged) = (about(&a.member, "about"), about(&Member::new(), "about"));
    let elsewhere = about(&a.member, "snapshot-0");
    let put = |sealed| json!({ "project": a.project, "sealed": sealed });
    let (own, forged, elsewhere) = (put(own), put(forged), put(elsewhere));

    let err = a.link.call("sealed.putAbout", forged).await.unwrap_err();
    assert_eq!(kind(&err), "forbidden", "{err}");
    a.link.call("sealed.putAbout", elsewhere).await.unwrap_err();
    let team = json!({ "team": a.team });
    let before = a.link.call("sealed.list", team.clone()).await.unwrap();
    assert_eq!(before["entries"][0]["about"], Value::Null, "{before}");
    a.link.call("sealed.putAbout", own.clone()).await.unwrap();
    let after = a.link.call("sealed.list", team).await.unwrap();
    assert_eq!(after["entries"][0]["project"], a.project.as_str());
    assert_eq!(after["entries"][0]["about"], own["sealed"], "{after}");
}

#[tokio::test]
async fn a_key_device_is_bound_only_to_the_account_device_that_proves_it() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let app = &server.running.app;
    let home = app.homes.get(&ships.id).unwrap();
    let row_a = app
        .accounts
        .device_by_token(&ships.token)
        .unwrap()
        .unwrap()
        .row;
    assert_eq!(home.keys_devices(row_a).unwrap(), [a.member.id()]);

    // The founder admits a second key device over her own connection: that
    // binds nothing to her.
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
    assert_eq!(home.keys_devices(row_a).unwrap(), [a.member.id()]);

    // Uploading signed changes binds nothing: anyone can relay one.
    let token = ships.admin.approve_device(&ships.id, "desk").await;
    let row_b = app.accounts.device_by_token(&token).unwrap().unwrap().row;
    let mut b = connect(&server.running.url(), &token).await.unwrap();
    let hers = a.member.seal(&a.key, &a.team, &a.project, "a1", b"x");
    let his = second.seal(&a.key, &a.team, &a.project, "b1", b"y");
    for change in [&hers, &his] {
        b.call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": change }),
        )
        .await
        .unwrap();
    }
    assert_eq!(home.keys_devices(row_b).unwrap(), Vec::<String>::new());

    // B proves it holds the second key device by answering its challenge.
    let challenge = b.call("link.challenge", json!({})).await.unwrap();
    let proof = second.sign_challenge(&challenge);
    let answer = json!({ "device": second.id(), "sig": proof });
    b.call("link.prove", answer.clone()).await.unwrap();
    assert_eq!(home.keys_devices(row_b).unwrap(), [second.id()]);

    // The same proof replayed works nowhere: the nonce is spent, and on
    // another connection it names another nonce and account device.
    let again = b.call("link.prove", answer.clone()).await.unwrap_err();
    assert_eq!(kind(&again), "forbidden", "{again}");
    a.link.call("link.challenge", json!({})).await.unwrap();
    let elsewhere = a.link.call("link.prove", answer).await.unwrap_err();
    assert_eq!(kind(&elsewhere), "forbidden", "{elsewhere}");
    assert_eq!(home.keys_devices(row_a).unwrap(), [a.member.id()]);

    // A key device that is not on the list cannot be proved at all.
    let stranger = Member::new();
    let err = a.link.prove(&stranger).await.unwrap_err();
    assert_eq!(kind(&err), "forbidden", "{err}");
}
