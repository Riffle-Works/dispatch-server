//! Running the real binaries: the server as its own process with its log in
//! a file, and dispatch-core cores with their own `DISPATCH_CORE_HOME`.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::support::Browser;

pub const SERVER: &str = env!("CARGO_BIN_EXE_dispatch-server");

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

pub fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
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
    pub fn files(&self) -> String {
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
pub struct Core {
    home: tempfile::TempDir,
    pub folder: tempfile::TempDir,
    token_file: PathBuf,
}

impl Core {
    pub fn new() -> Core {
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

    pub fn try_run(&self, args: &[&str]) -> std::process::Output {
        self.command().args(args).arg("--json").output().unwrap()
    }

    pub fn run(&self, args: &[&str]) -> Value {
        let out = self.try_run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Sign this core in to `team`, approved in `browser`.
    pub async fn sign_in(&self, url: &str, browser: &mut Browser, team: &str) -> String {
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
    pub fn add_server(&self, url: &str) {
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

    pub fn titles(&self) -> Vec<String> {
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
    pub fn state(&self, id: &str) -> (Value, Value, Vec<Value>) {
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
