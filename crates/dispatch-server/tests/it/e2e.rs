//! The phase's done-check, with the real binaries: a server, and real
//! dispatch-core cores signed in with their own `server login` and linked
//! to it over their own WebSocket (`machine add --server`). Two
//! people share a board through the server and cannot both claim a task;
//! the server's files and its log hold no readable content; a core that
//! vanishes is marked silent in the team's line; one core leads, and when
//! it stops the server names the other, which takes over.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::core::connect;
use crate::real::{Core, ServerProcess, wait_until};
use crate::support::Browser;

/// What Alice's side made: her core, the team, the key team, the task and
/// the sealed project.
struct Alice {
    ada: Browser,
    core: Core,
    team: String,
    keys_team: String,
    id: String,
    sealed: String,
    token: String,
}

/// Ada signs in on the website, sets up a team, links her core, founds the
/// keys and shares a project with one secret task.
async fn link_alice(url: &str) -> Alice {
    let mut ada = Browser::new(url);
    ada.get("/auth/dev?login=ada&next=/").await;
    let team = ada.create_team("Ships").await;
    let alice = Core::new();
    let token = alice.sign_in(url, &mut ada, &team).await;
    alice.add_server(url);
    let founded = alice.run(&["team", "found", "--machine", "team", "--name", "alice"]);
    let keys_team = founded["team"].as_str().unwrap().to_owned();
    alice.run(&[
        "project",
        "add",
        alice.folder.path().to_str().unwrap(),
        "--name",
        "work",
    ]);
    let secret = alice.run(&[
        "task",
        "create",
        "Secret launch plan Zephyr",
        "--status",
        "ready",
    ]);
    let id = secret["task"]["id"].as_str().unwrap().to_owned();
    let shared = alice.run(&["project", "share", "--team", &keys_team]);
    let sealed = shared["home"]["project"].as_str().unwrap().to_owned();
    wait_until("alice's board after sharing", || {
        alice.titles() == ["Secret launch plan Zephyr"]
    });

    Alice {
        ada,
        core: alice,
        team,
        keys_team,
        id,
        sealed,
        token,
    }
}

/// Bob follows Ada's invite link, signs in, links his core, and joins the
/// keys with the link Alice's core made. Returns his core, his device token
/// and the two links.
async fn join_bob(url: &str, a: &mut Alice) -> (Core, String, String, String) {
    let (alice, team, keys_team, sealed) = (&a.core, &a.team, &a.keys_team, &a.sealed);
    let join = a.ada.invite(team).await;
    let mut bob = Browser::new(url);
    assert!(bob.get(&join).await.body.contains("Join Ships"));
    bob.get(&format!("/auth/dev?login=bob&next={join}")).await;
    bob.post(&join, &[]).await;
    let bobs = Core::new();
    let bob_token = bobs.sign_in(url, &mut bob, team).await;
    bobs.add_server(url);
    let key_link = alice.run(&["team", "invite", keys_team])["link"]
        .as_str()
        .unwrap()
        .to_owned();
    bobs.run(&["team", "join", &key_link, "--name", "bob"]);
    bobs.run(&[
        "project",
        "link",
        "--machine",
        "team",
        "--project",
        sealed,
        "--path",
        bobs.folder.path().to_str().unwrap(),
        "--team",
        keys_team,
    ]);
    wait_until("bob to see the board", || bobs.titles() == alice.titles());

    (bobs, bob_token, join, key_link)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_people_share_a_board_through_the_server_that_cannot_read_it() {
    let server = ServerProcess::start();
    let url = server.url.clone();

    let mut a = link_alice(&url).await;
    let (bobs, bob_token, join, key_link) = join_bob(&url, &mut a).await;
    let (alice, id, keys_team, sealed, ada_token) =
        (&a.core, &a.id, &a.keys_team, &a.sealed, &a.token);

    // Both claim the task; one claim holds, on both cores alike.
    alice.run(&["task", "claim", id, "--holder", "alice-run"]);
    let _ = bobs.try_run(&["task", "claim", id, "--holder", "bob-run"]);
    wait_until("both cores to agree", || {
        let (a, b) = (alice.state(id), bobs.state(id));
        a == b && a.1 == false
    });
    let (_, _, holders) = alice.state(id);
    assert_eq!(holders.len(), 1, "one claim, not two: {holders:?}");
    bobs.run(&["task", "create", "Bob's follow-up"]);
    wait_until("alice to see bob's task", || {
        alice.titles().contains(&"Bob's follow-up".to_owned())
    });

    // The server's files hold none of it.
    let files = server.files();
    assert!(
        files.contains(sealed.as_str()),
        "the files searched are the server's"
    );
    for plain in ["Zephyr", "alice-run", "bob-run", "follow-up"] {
        assert!(!files.contains(plain), "`{plain}` is in the server's files");
    }

    // Bob's core goes away; the server marks his device silent.
    let bob_key = bobs.run(&["team", "devices", keys_team])["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["me"] == true)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(bobs);
    let mut watcher = connect(&url, ada_token).await.unwrap();
    wait_for_silent(&mut watcher, &bob_key, keys_team).await;

    // The log names methods and ids, never content, tokens or secrets.
    let log = std::fs::read_to_string(&server.log).unwrap();
    assert!(log.contains("method=sealed.submit"), "{log}");
    // Each core proved its key device on its own link once on the list.
    let proved = log
        .lines()
        .filter(|l| l.contains("method=link.prove") && l.contains("outcome=ok"))
        .count();
    assert!(proved >= 2, "both cores proved their key device: {log}");
    assert!(
        !log.contains("method=machine.whoami"),
        "a core never asks a server its machine id"
    );
    let key_secret = key_link.rsplit('#').next().unwrap();
    let invite_token = join.trim_start_matches("/join/");
    for leak in [
        "Zephyr",
        "alice-run",
        key_secret,
        invite_token,
        ada_token.trim(),
        bob_token.trim(),
    ] {
        assert!(!log.contains(leak), "the log holds `{leak}`");
    }
    assert!(!log.contains('{'), "no JSON in the log: {log}");
}

/// Wait until the line says the device holding `key` went silent, naming
/// the key team the cores know the team by.
async fn wait_for_silent(watcher: &mut crate::core::Link, key: &str, keys_team: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let line = watcher
            .call("line.hello", json!({ "after": 0 }))
            .await
            .unwrap();
        let silent = line["entries"].as_array().unwrap().iter().any(|e| {
            e["command"]["kind"] == "device.silent"
                && e["command"]["team"] == keys_team
                && e["command"]["devices"]
                    .as_array()
                    .is_some_and(|d| d.iter().any(|k| k == key))
        });
        if silent {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "bob's device was never marked silent: {line}"
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// The core that leads the team's shared project, as `core`'s board says.
fn lead(core: &Core, keys_team: &str) -> Value {
    core.run(&["call", "overseer.leads"])["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["team"] == keys_team)
        .map_or(Value::Null, |p| p["lead"]["core"].clone())
}

fn machine_id(core: &Core) -> Value {
    core.run(&["call", "machine.whoami"])["id"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_core_leads_and_another_takes_over_when_it_stops() {
    let server = ServerProcess::start();
    let url = server.url.clone();
    let mut a = link_alice(&url).await;
    let (bobs, ..) = join_bob(&url, &mut a).await;
    let (alice, keys_team) = (&a.core, a.keys_team.clone());
    let (alice_id, bob_id) = (machine_id(alice), machine_id(&bobs));

    // Alice's device signed in first: the server names it, and her core
    // writes itself in as lead, which Bob's board shows too.
    wait_until("one lead on both boards", || {
        lead(alice, &keys_team) == alice_id && lead(&bobs, &keys_team) == alice_id
    });

    // Alice's core stops; once it is silent the server names Bob's, which
    // replaces her in the line.
    alice.run(&["core", "stop"]);
    wait_until("bob to take over", || lead(&bobs, &keys_team) == bob_id);
    let log = std::fs::read_to_string(&server.log).unwrap();
    assert!(log.contains("method=presence.willing"), "{log}");
}

/// The sessions `core` lists, ended ones included.
fn sessions(core: &Core) -> Vec<Value> {
    core.run(&["call", "session.list", r#"{"ended":true}"#])["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn teammates_see_each_others_sessions_through_the_server() {
    let server = ServerProcess::start();
    let url = server.url.clone();
    let mut a = link_alice(&url).await;
    let (bobs, ..) = join_bob(&url, &mut a).await;
    let (alice, id) = (&a.core, a.id.clone());
    let alice_machine = machine_id(alice);

    // A terminal of Alice's holds the shared task: Bob's core lists it,
    // with her machine, and nothing on his side can act on it.
    let terminal = alice.run(&["call", "terminal.run", r#"{"argv":["sleep","300"]}"#]);
    let session = terminal["id"].as_str().unwrap().to_owned();
    alice.run(&["task", "claim", &id, "--holder", &session]);
    let theirs = || {
        sessions(&bobs)
            .into_iter()
            .find(|s| s["machine"] == alice_machine && s["task"] == id.as_str())
    };
    wait_until("bob to see alice's session", || theirs().is_some());
    let seen = theirs().unwrap();
    assert!(
        seen["id"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/{session}"))
    );
    let refused = bobs.try_run(&[
        "call",
        "terminal.kill",
        &json!({ "terminal": seen["id"] }).to_string(),
    ]);
    assert!(!refused.status.success(), "bob cannot end alice's terminal");

    // It ends on Alice's machine; Bob sees it end.
    alice.run(&[
        "call",
        "terminal.kill",
        &json!({ "terminal": session }).to_string(),
    ]);
    wait_until("bob to see alice's session end", || {
        theirs().is_some_and(|s| s["state"] == "ended")
    });

    // The server's files never name the session's machine: records go
    // sealed.
    let files = server.files();
    assert!(!files.contains(alice_machine.as_str().unwrap()));
}
