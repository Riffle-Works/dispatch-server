//! Helpers: a server in this process on 127.0.0.1 with fake sign-in, and a
//! browser that keeps cookies.

use std::collections::HashMap;
use std::sync::Arc;

use dispatch_server::auth::Providers;
use dispatch_server::auth::fake::Fake;
use dispatch_server::clock::Clock;
use dispatch_server::{Config, Deps, Running};

/// A running server with its data in a temporary directory.
pub struct Server {
    pub running: Running,
    pub data: tempfile::TempDir,
}

pub fn deps() -> Deps {
    Deps {
        providers: Providers::default()
            .with(Arc::new(Fake { name: "github" }))
            .with(Arc::new(Fake { name: "linear" })),
        clock: Clock::system(),
    }
}

impl Server {
    pub async fn start() -> Server {
        Server::start_with(|_| {}).await
    }

    /// Start with the config changed by `edit`.
    pub async fn start_with(edit: impl FnOnce(&mut Config)) -> Server {
        let data = tempfile::tempdir().unwrap();
        let mut config = Config::local(data.path().to_path_buf());
        edit(&mut config);
        let running = dispatch_server::start(config, deps()).await.unwrap();
        Server { running, data }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.running.url())
    }

    pub fn browser(&self) -> Browser {
        Browser {
            base: self.running.url(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            cookies: HashMap::new(),
        }
    }
}

/// A browser: follows nothing by itself, keeps cookies.
pub struct Browser {
    pub base: String,
    http: reqwest::Client,
    cookies: HashMap<String, String>,
}

/// A response's status, where it redirects, and its body.
#[derive(Debug)]
pub struct Page {
    pub status: u16,
    pub location: Option<String>,
    pub body: String,
}

impl Browser {
    fn cookie_header(&self) -> String {
        self.cookies
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn send(&mut self, req: reqwest::RequestBuilder) -> Page {
        let res = req
            .header("cookie", self.cookie_header())
            .send()
            .await
            .unwrap();
        for set in res.headers().get_all("set-cookie") {
            let pair = set.to_str().unwrap().split(';').next().unwrap();
            let (k, v) = pair.split_once('=').unwrap();
            self.cookies.insert(k.to_owned(), v.to_owned());
        }
        let status = res.status().as_u16();
        let location = res
            .headers()
            .get("location")
            .map(|l| l.to_str().unwrap().to_owned());
        Page {
            status,
            location,
            body: res.text().await.unwrap(),
        }
    }

    pub async fn get(&mut self, path: &str) -> Page {
        let req = self.http.get(format!("{}{path}", self.base));
        self.send(req).await
    }

    pub async fn post(&mut self, path: &str, form: &[(&str, &str)]) -> Page {
        let req = self.http.post(format!("{}{path}", self.base)).form(form);
        self.send(req).await
    }

    /// Sign in (or link, when signed in) through a fake provider.
    pub async fn sign_in(&mut self, provider: &str, subject: &str, login: &str) -> Page {
        let start = self.get(&format!("/auth/{provider}?next=/")).await;
        let to = start.location.unwrap();
        let state = to.split("state=").nth(1).unwrap().to_owned();
        let back = format!("/auth/{provider}/callback?state={state}&code={subject}:{login}");
        self.get(&back).await
    }

    /// Create a team; returns its id.
    pub async fn create_team(&mut self, name: &str) -> String {
        let page = self.post("/teams", &[("name", name)]).await;
        page.location
            .unwrap()
            .trim_start_matches("/teams/")
            .to_owned()
    }

    /// Make an invite link for a team; returns its path, `/join/<token>`.
    pub async fn invite(&mut self, team: &str) -> String {
        let page = self.post(&format!("/teams/{team}/invites"), &[]).await;
        let at = page.body.find("/join/").unwrap();
        let rest = &page.body[at..];
        rest[..rest.find('<').unwrap()].to_owned()
    }

    /// Run device sign-in for a core, approved for `team` by this person;
    /// returns the device token.
    pub async fn approve_device(&mut self, team: &str, client: &str) -> String {
        let http = reqwest::Client::new();
        let code: serde_json::Value = http
            .post(format!("{}/api/device/code", self.base))
            .json(&serde_json::json!({ "client": client }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let user_code = code["userCode"].as_str().unwrap().to_owned();
        let page = self
            .post(
                "/device",
                &[("code", &user_code), ("team", team), ("action", "approve")],
            )
            .await;
        assert_eq!(page.status, 200, "{}", page.body);
        let token: serde_json::Value = http
            .post(format!("{}/api/device/token", self.base))
            .json(&serde_json::json!({ "deviceCode": code["deviceCode"] }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(token["status"], "ok", "{token}");
        token["token"].as_str().unwrap().to_owned()
    }
}
