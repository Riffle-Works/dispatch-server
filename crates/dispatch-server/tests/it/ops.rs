//! Step 14: backups, limits on rates and sizes, and logs that hold no
//! content.

use dispatch_server::clock::Clock;
use serde_json::json;

use crate::core::{Member, connect};
use crate::link::host;
use crate::real::ServerProcess;
use crate::support::{Browser, Server};

#[tokio::test]
async fn a_restore_from_backup_serves_the_same_sealed_data() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    for i in 0..3 {
        let change = a
            .member
            .seal(&a.key, &a.team, &a.project, &format!("c{i}"), b"x");
        a.link
            .call(
                "sealed.submit",
                json!({ "project": a.project, "sealed": change }),
            )
            .await
            .unwrap();
    }
    let hello = json!({ "project": a.project, "after": 0 });
    let before = a.link.call("sealed.hello", hello.clone()).await.unwrap();

    // Taken while the server serves.
    let backups = tempfile::tempdir().unwrap();
    let out = backups.path().join("copy");
    let copied = dispatch_server::ops::backup(server.data.path(), &out).unwrap();
    assert!(
        copied >= 3,
        "accounts, the team's home, its line and log: {copied}"
    );
    drop(server);

    let restored =
        Server::start_in(backups, |c| c.data_dir = out.clone(), Clock::system(), None).await;
    let mut link = connect(&restored.running.url(), &ships.token)
        .await
        .unwrap();
    assert_eq!(link.call("sealed.hello", hello).await.unwrap(), before);
    let roster = link
        .call("team.roster", json!({ "team": a.team }))
        .await
        .unwrap();
    assert_eq!(roster["entries"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn rates_and_sizes_are_limited() {
    let server = Server::start_with(|c| {
        c.rate_per_s = 1;
        c.rate_burst = 5;
    })
    .await;
    let ships = server.team("ada", "Ships").await;
    let mut link = connect(&server.running.url(), &ships.token).await.unwrap();
    let mut slowed = 0;
    for _ in 0..10 {
        if let Err(e) = link.call("core.status", json!({})).await {
            assert_eq!(e["data"]["kind"], "unavailable", "{e}");
            slowed += 1;
        }
    }
    assert!(slowed >= 4, "the burst is five: {slowed} slowed");

    // One address asking for device codes over and over is slowed down.
    let http = reqwest::Client::new();
    let mut statuses = Vec::new();
    for _ in 0..70 {
        let res = http
            .post(server.url("/api/device/code"))
            .json(&json!({ "client": "x" }))
            .send()
            .await
            .unwrap();
        statuses.push(res.status().as_u16());
    }
    assert!(statuses.contains(&429), "{statuses:?}");

    // A body past a megabyte is refused before any handler reads it.
    // Only just past it: with more unread, the refusal can reset the socket
    // while the client still writes, and there is no 413 to read.
    let big = "x".repeat(1 << 20);
    let res = http
        .post(server.url("/teams"))
        .form(&[("name", big.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 413);
    let pad = json!({ "pad": "x".repeat(9 << 20) });
    let refused = link.call("core.status", pad).await;
    assert!(refused.is_err(), "a message past the cap closes the link");
}

#[tokio::test]
async fn the_log_holds_no_payloads_tokens_or_secrets() {
    let server = ServerProcess::start();
    let url = server.url.clone();
    let mut ada = Browser::new(&url);
    ada.get("/auth/dev?login=ada&next=/").await;
    let team = ada.create_team("Ships").await;
    let token = ada.approve_device(&team, "laptop").await;
    let join = ada.invite(&team).await;
    let invite_token = join.trim_start_matches("/join/").to_owned();
    ada.get(&join).await;
    ada.get("/auth/github/callback?code=CODE-SECRET-1&state=STATE-SECRET-2")
        .await;
    ada.get("/device?code=USER-CODE-3").await;
    reqwest::Client::new()
        .post(format!("{url}/api/device/code"))
        .json(&json!({ "client": "laptop", "invite": "INVITE-ID-5" }))
        .send()
        .await
        .unwrap();

    let mut link = connect(&url, &token).await.unwrap();
    let member = Member::new();
    let keys_team = crate::core::key_team();
    link.call("team.host", json!({ "founding": member.found(&keys_team) }))
        .await
        .unwrap();
    let project = link
        .call("sealed.create", json!({ "team": keys_team }))
        .await
        .unwrap()["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let key = keys::seal::TeamKey::generate();
    let sealed = member.seal(&key, &keys_team, &project, "c1", b"Zephyr");
    let ct = sealed["ct"].as_str().unwrap().to_owned();
    link.call(
        "sealed.submit",
        json!({ "project": project, "sealed": sealed }),
    )
    .await
    .unwrap();
    // A run is logged with its size, and as the refusal it stopped at.
    let run = json!({ "changes": [
        { "project": project, "sealed": sealed },
        { "project": "PARAM-SECRET-4", "sealed": sealed },
    ] });
    link.call("sealed.submitMany", run).await.unwrap();
    let _ = link
        .call(
            "method.with\nnewline",
            json!({ "smuggled": "PARAM-SECRET-4" }),
        )
        .await;
    drop(link);

    let log = std::fs::read_to_string(&server.log).unwrap();
    assert!(log.contains("http method=GET path=/join/redacted"), "{log}");
    assert!(log.contains("method=sealed.submit"), "{log}");
    let many = log.lines().find(|l| l.contains("method=sealed.submitMany"));
    let many = many.expect("a line for the run");
    assert!(many.contains("outcome=invalid_params"), "{many}");
    assert!(many.ends_with("changes=2"), "{many}");
    assert!(log.contains("method=unknown"), "{log}");
    for secret in [
        token.as_str(),
        invite_token.as_str(),
        "CODE-SECRET-1",
        "STATE-SECRET-2",
        "USER-CODE-3",
        "PARAM-SECRET-4",
        "INVITE-ID-5",
        &ct[..24],
        "Zephyr",
        "ds_session",
    ] {
        assert!(!log.contains(secret), "the log holds `{secret}`:\n{log}");
    }
    assert!(log.lines().all(|l| !l.contains('{')), "no JSON in the log");
}
