//! Step 8: the server writes "this device went silent" into the team's line
//! in the clear.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::connect;
use crate::support::Server;

#[tokio::test]
async fn a_core_that_vanishes_is_marked_silent() {
    // Two seconds stand in for the two minutes, which presence tests at the
    // decision itself.
    let server = Server::start_with(|c| c.silence_ms = 2_000).await;
    let mut ships = server.team("ada", "Ships").await;
    let watcher_token = ships.admin.approve_device(&ships.id, "watcher").await;
    let mut gone = connect(&server.running.url(), &ships.token).await.unwrap();
    gone.call("core.status", json!({})).await.unwrap();
    drop(gone);
    let gone_id = server.running.app.accounts.devices_of(&ships.id).unwrap()[0]
        .id
        .clone();

    let mut watcher = connect(&server.running.url(), &watcher_token)
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let facts = loop {
        let line = watcher
            .call("line.hello", json!({ "after": 0 }))
            .await
            .unwrap();
        let facts: Vec<serde_json::Value> = line["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["command"].clone())
            .collect();
        if facts.iter().any(|f| f["kind"] == "device.silent") {
            break facts;
        }
        assert!(Instant::now() < deadline, "no silence noted: {facts:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let silent: Vec<_> = facts
        .iter()
        .filter(|f| f["kind"] == "device.silent")
        .collect();
    assert_eq!(silent.len(), 1, "{facts:?}");
    assert_eq!(silent[0]["accountDevice"], gone_id.as_str());
    assert!(silent[0]["team"].is_null(), "no key team founded here yet");
    assert!(
        facts
            .iter()
            .any(|f| f["kind"] == "device.connected" && f["accountDevice"] == gone_id.as_str()),
        "{facts:?}"
    );
}
