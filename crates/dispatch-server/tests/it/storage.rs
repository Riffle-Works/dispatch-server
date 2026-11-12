//! Step 7: the sealed log, sealed snapshots and sealed run logs are all the
//! server keeps, and run logs go after 30 days.

use dispatch_server::clock::Clock;
use serde_json::json;

use crate::link::host;
use crate::support::Server;

#[tokio::test]
async fn searching_every_file_the_server_wrote_for_a_task_title_finds_nothing() {
    let clock = Clock::at(1_800_000_000_000);
    let server = Server::start_full(|_| {}, clock.clone()).await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let task = br#"{"kind":"create","title":"Secret launch plan Zephyr","holder":"ada-run"}"#;
    let change = a.member.seal(&a.key, &a.team, &a.project, "c1", task);
    a.link
        .call(
            "sealed.submit",
            json!({ "project": a.project, "sealed": change }),
        )
        .await
        .unwrap();
    let snapshot = a.member.seal_snapshot(&a.key, &a.team, &a.project, 1, task);
    a.link
        .call(
            "sealed.putSnapshot",
            json!({ "project": a.project, "n": 1, "sealed": snapshot }),
        )
        .await
        .unwrap();
    let chunk = a.member.seal(
        &a.key,
        &a.team,
        &a.project,
        "log-1",
        b"Zephyr agent transcript",
    );
    let appended = a
        .link
        .call("runlog.append", json!({ "run": "r-1", "sealed": chunk }))
        .await
        .unwrap();
    assert_eq!(appended["n"], 1);

    let bytes = server.all_bytes();
    assert!(
        bytes.contains(&a.project),
        "the files are the ones searched"
    );
    assert!(
        !bytes.contains("Zephyr"),
        "no task title or run log in any file"
    );
    assert!(!bytes.contains("ada-run"), "nor a claim's holder");

    // A new device starts from the snapshot.
    let hello = a
        .link
        .call("sealed.hello", json!({ "project": a.project, "after": 0 }))
        .await
        .unwrap();
    assert_eq!(hello["value"]["n"], 1);

    // Thirty days on, the run log is gone; the board's log is not.
    clock.advance(dispatch_server::home::RETENTION_MS + 1);
    dispatch_server::sweep::round(&server.running.app, true);
    let read = a
        .link
        .call("runlog.read", json!({ "run": "r-1", "after": 0 }))
        .await
        .unwrap();
    assert_eq!(read["entries"], json!([]));
    let hello = a
        .link
        .call("sealed.hello", json!({ "project": a.project, "after": 1 }))
        .await
        .unwrap();
    assert_eq!(hello["entries"], json!([]));
    assert!(server.all_bytes().contains("snapshot-1"));
}
