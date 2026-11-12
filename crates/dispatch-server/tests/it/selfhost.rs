//! Step 12: a team leaves a server with its sealed data and is served from a
//! fresh one: the same binary, one data directory, no billing.

use std::process::Command;

use dispatch_server::clock::Clock;
use serde_json::json;

use crate::core::connect;
use crate::link::host;
use crate::support::Server;

#[tokio::test]
async fn a_fresh_server_serves_a_team_imported_from_another() {
    let old = Server::start().await;
    let mut ships = old.team("ada", "Ships").await;
    let mut a = host(&old, &ships).await;
    let change = a.member.seal(&a.key, &a.team, &a.project, "c1", b"x");
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": change }),
        )
        .await
        .unwrap();
    let bundle = ships
        .admin
        .get(&format!("/teams/{}/export", ships.id))
        .await
        .body;
    let file = old.data.path().join("ships.json");
    std::fs::write(&file, &bundle).unwrap();

    // A fresh machine: an empty data directory and the same binary.
    let fresh = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dispatch-server"))
        .args(["import", "--file"])
        .arg(&file)
        .env("DATA_DIR", fresh.path())
        .env("PUBLIC_URL", "http://new.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = String::from_utf8(out.stdout).unwrap();
    let join = printed
        .split_whitespace()
        .find_map(|w| w.strip_prefix("http://new.invalid"))
        .unwrap()
        .to_owned();
    let new = Server::start_in(fresh, |_| {}, Clock::system(), None).await;

    // Ada takes the team over there, signs a core in, and reads the same
    // sealed log and device list.
    let mut ada = new.browser();
    ada.sign_in("github", "ada", "ada").await;
    let joined = ada.post(&join, &[]).await;
    assert_eq!(joined.location.unwrap(), format!("/teams/{}", ships.id));
    assert!(
        ada.get(&format!("/teams/{}", ships.id))
            .await
            .body
            .contains("Make an invite link")
    );
    let token = ada.approve_device(&ships.id, "laptop").await;
    let mut link = connect(&new.running.url(), &token).await.unwrap();
    let hello = link
        .call("sealed.hello", json!({ "project": a.project, "after": 0 }))
        .await
        .unwrap();
    assert_eq!(hello["entries"][0]["command"], change);
    let roster = link
        .call("team.roster", json!({ "team": a.team }))
        .await
        .unwrap();
    assert_eq!(roster["entries"].as_array().unwrap().len(), 1);
    let more = a.member.seal(&a.key, &a.team, &a.project, "c2", b"y");
    let lined = link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": more }),
        )
        .await
        .unwrap();
    assert_eq!(lined["n"], 2, "the line goes on where it was");
    assert!(
        new.running.app.billing.is_none(),
        "self-hosted: no billing configured"
    );
}
