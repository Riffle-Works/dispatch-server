//! The phase's done-check, with the real binaries: a server, and real
//! dispatch-core cores linked to it through `dispatch-server bridge`. Two
//! people share a board through the server and cannot both claim a task;
//! the server's files and its log hold no readable content; a core that
//! vanishes is marked silent in the team's line.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::core::connect;
use crate::support::Browser;

const SERVER: &str = env!("CARGO_BIN_EXE_dispatch-server");

/// dispatch-core's binary: `DISPATCH_CORE_BIN`, or the debug build in the
/// checkout next to this repository (`just core-bin` makes it).
fn core_bin() -> PathBuf {
    if let Ok(bin) = std::env::var("DISPATCH_CORE_BIN") {
        return PathBuf::from(bin);
    }
    let bin = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../dispatch-core/target/debug/dispatch-core");
    assert!(
        bin.exists(),
        "no dispatch-core binary at {}: run `just core-bin`",
        bin.display()
    );
    bin
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The server, run as its own process with its log in a file.
pub struct ServerProcess {
    child: Child,
    data: tempfile::TempDir,
    pub log: PathBuf,
    pub url: String,
}

impl ServerProcess {
    pub fn start() -> ServerProcess {
        let data = tempfile::tempdir().unwrap();
        let log = data.path().join("server.log");
        let child = Command::new(SERVER)
            .arg("serve")
            .env("DATA_DIR", data.path().join("data"))
            .env("BIND", "127.0.0.1")
            .env("PORT", "0")
            .env("DISPATCH_DEV_LOGIN", "1")
            .env("DISPATCH_SILENCE_MS", "3000")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let mut url = String::new();
        wait_until("the server to listen", || {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            if let Some(line) = text.lines().find(|l| l.contains("listening on")) {
                url = format!("http://{}", line.rsplit(' ').next().unwrap());
                true
            } else {
                false
            }
        });
        ServerProcess {
            child,
            data,
            log,
            url,
        }
    }

    /// Every byte of every file under the data directory, as text.
    fn files(&self) -> String {
        fn walk(dir: &Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    out.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
        }
        let mut out = String::new();
        walk(&self.data.path().join("data"), &mut out);
        out
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One person's core, with its own `DISPATCH_CORE_HOME` under /tmp.
struct Core {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    token_file: PathBuf,
}

impl Core {
    fn new() -> Core {
        let home = tempfile::Builder::new()
            .prefix("dsc-")
            .tempdir_in("/tmp")
            .unwrap();
        let token_file = home.path().join("server.token");
        Core {
            home,
            folder: tempfile::Builder::new().prefix("proj-").tempdir().unwrap(),
            token_file,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(core_bin());
        cmd.env("DISPATCH_CORE_HOME", self.home.path())
            .env("DISPATCH_SESSION", "test")
            .env("SHELL", "/bin/sh")
            .current_dir(self.folder.path())
            .stdin(Stdio::null());
        cmd
    }

    fn try_run(&self, args: &[&str]) -> std::process::Output {
        self.command().args(args).arg("--json").output().unwrap()
    }

    fn run(&self, args: &[&str]) -> Value {
        let out = self.try_run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Sign this core in to `team`, approved in `browser`.
    async fn sign_in(&self, url: &str, browser: &mut Browser, team: &str) -> String {
        let mut login = Command::new(SERVER)
            .args(["login", "--server", url, "--token-file"])
            .arg(&self.token_file)
            .args(["--client", "laptop"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut first = String::new();
        BufReader::new(login.stdout.as_mut().unwrap())
            .read_line(&mut first)
            .unwrap();
        let code = first
            .trim()
            .trim_end_matches('.')
            .rsplit(' ')
            .next()
            .unwrap()
            .to_owned();
        let page = browser
            .post(
                "/device",
                &[("code", &code), ("team", team), ("action", "approve")],
            )
            .await;
        assert!(page.body.contains("Approved"), "{}", page.body);
        assert!(login.wait().unwrap().success());
        std::fs::read_to_string(&self.token_file).unwrap()
    }

    /// Add the server as a machine through the bridge, and wait for it.
    fn add_server(&self, url: &str) {
        let token_file = self.token_file.to_str().unwrap();
        let mut add = self.command();
        add.args(["machine", "add", "team"]);
        for word in [
            SERVER,
            "bridge",
            "--server",
            url,
            "--token-file",
            token_file,
        ] {
            add.args(["--command", word]);
        }
        assert!(add.arg("--json").output().unwrap().status.success());
        wait_until("the server to be reachable", || {
            self.run(&["machine", "list"])["machines"][0]["status"]["state"] == "up"
        });
    }

    fn titles(&self) -> Vec<String> {
        let mut titles: Vec<String> = self.run(&["task", "list", "--all"])["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["fields"]["title"].as_str().unwrap().to_owned())
            .collect();
        titles.sort();
        titles
    }

    /// The task's status, whether it is pending, and the claims' holders.
    fn state(&self, id: &str) -> (Value, Value, Vec<Value>) {
        let task = self.run(&["task", "get", id]);
        let holders = self.run(&["call", "events.subscribe"])["claims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["holder"].clone())
            .collect();
        (
            task["fields"]["status"].clone(),
            task["pending"].clone(),
            holders,
        )
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.command().args(["core", "stop"]).output();
    }
}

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
    wait_for_silent(&mut watcher, &bob_key).await;

    // The log names methods and ids, never content, tokens or secrets.
    let log = std::fs::read_to_string(&server.log).unwrap();
    assert!(log.contains("method=sealed.submit"), "{log}");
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

/// Wait until the line says the device holding `key` went silent.
async fn wait_for_silent(watcher: &mut crate::core::Link, key: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let line = watcher
            .call("line.hello", json!({ "after": 0 }))
            .await
            .unwrap();
        let silent = line["entries"].as_array().unwrap().iter().any(|e| {
            e["command"]["kind"] == "device.silent"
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
