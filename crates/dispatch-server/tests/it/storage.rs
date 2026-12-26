//! Step 7: the sealed log, sealed snapshots and sealed run logs are all the
//! server keeps, and run logs go after 30 days.

use dispatch_server::clock::Clock;
use serde_json::{Value, json};

use crate::core::connect;
use crate::link::{Hosted, host};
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

/// Submit changes until the project's log ends at `last`; the sealed bytes.
async fn submit_to(a: &mut Hosted, last: u64) -> Vec<Value> {
    let mut sent = Vec::new();
    for i in 1..=last {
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
        sent.push(change);
    }
    sent
}

async fn put_snapshot(a: &mut Hosted, n: u64) -> Value {
    let sealed = a
        .member
        .seal_snapshot(&a.key, &a.team, &a.project, n, b"board");
    a.link
        .call(
            "sealed.putSnapshot",
            json!({ "project": a.project, "n": n, "sealed": sealed }),
        )
        .await
        .unwrap();
    sealed
}

#[tokio::test]
async fn hello_sends_the_snapshot_to_a_core_behind_it_or_new_and_to_no_other() {
    let clock = Clock::at(1_800_000_000_000);
    let server = Server::start_full(|_| {}, clock).await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let sent = submit_to(&mut a, 3).await;
    let entries = |after: usize| -> Vec<Value> {
        (after..3)
            .map(|i| {
                json!({ "n": i + 1, "cid": sent[i]["header"]["outer"], "atMs": 1_800_000_000_000_i64,
                        "actor": a.member.id(), "command": sent[i] })
            })
            .collect()
    };
    let without = |after: usize| json!({ "entries": entries(after) });
    let expected: Vec<(u64, Value)> = vec![(0, without(0)), (1, without(1)), (3, without(3))];
    let project = a.project.clone();
    for (after, want) in expected {
        let hello = json!({ "project": project, "after": after });
        let got = a.link.call("sealed.hello", hello).await.unwrap();
        assert_eq!(got.to_string(), want.to_string(), "no snapshot, {after}");
    }

    let mut with = json!({ "entries": entries(2) });
    let (at_2, at_3, past) = (without(2), without(3), without(3));
    let sealed = put_snapshot(&mut a, 2).await;
    with["value"] = json!({ "n": 2, "sealed": sealed, "atMs": 1_800_000_000_000_i64 });
    for (after, want) in [
        (0, &with),
        (1, &with),
        (2, &at_2),
        (3, &at_3),
        (u64::MAX, &past),
    ] {
        let hello = json!({ "project": project, "after": after });
        let got = a.link.call("sealed.hello", hello).await.unwrap();
        assert_eq!(got.to_string(), want.to_string(), "snapshot at 2, {after}");
    }
}

#[tokio::test]
async fn a_poll_from_a_core_that_is_up_to_date_does_not_read_the_snapshot() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    submit_to(&mut a, 2).await;
    put_snapshot(&mut a, 2).await;
    // Unreadable as text: whoever reads the snapshot itself fails.
    let team_db = server
        .data
        .path()
        .join("teams")
        .join(&ships.id)
        .join("team.db");
    rusqlite::Connection::open(team_db)
        .unwrap()
        .execute("UPDATE hosted_snapshots SET sealed = X'FF'", [])
        .unwrap();
    let project = a.project.clone();
    let hello = |after: u64| json!({ "project": project, "after": after });
    let polled = a.link.call("sealed.hello", hello(2)).await.unwrap();
    assert_eq!(polled, json!({ "entries": [] }));
    let behind = a.link.call("sealed.hello", hello(1)).await;
    assert!(behind.is_err(), "a core behind it does read it");
}

#[tokio::test]
async fn a_snapshot_that_lands_while_cores_poll_leaves_no_gap_in_what_they_get() {
    const LAST: u64 = 40;
    let server = Server::start_with(|c| c.rate_burst = 100_000).await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let mut poller = connect(&server.running.url(), &ships.token).await.unwrap();
    let project = a.project.clone();
    let poll = async {
        let mut after = 1;
        while after < LAST {
            let hello = json!({ "project": project, "after": after });
            let got = poller.call("sealed.hello", hello).await.unwrap();
            if let Some(value) = got.get("value") {
                let n = value["n"].as_u64().unwrap();
                assert!(n > after, "a snapshot only for a core behind it");
                let outer = &value["sealed"]["header"]["outer"];
                assert_eq!(outer, &json!(format!("snapshot-{n}")));
                after = n;
            }
            for entry in got["entries"].as_array().unwrap() {
                after += 1;
                assert_eq!(entry["n"], after, "the next entry, none missing");
            }
        }
    };
    let write = async {
        for n in 1..=LAST {
            let change = a
                .member
                .seal(&a.key, &a.team, &a.project, &format!("c{n}"), b"x");
            let submit = json!({ "project": a.project, "sealed": change });
            a.link.call("sealed.submit", submit).await.unwrap();
            put_snapshot(&mut a, n).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::join!(poll, write)
    })
    .await
    .expect("the poller reaches the last entry");
}
