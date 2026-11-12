//! Sign in with GitHub: an OAuth app (a client id and secret). The server
//! asks only for `read:user`, keeps nothing but the numeric user id and login,
//! and drops the access token as soon as it has read them.
//!
//! Docs: <https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps>.

use serde::Deserialize;

use super::{Pending, Provider, http_client, with_query};
use crate::accounts::Identity;

#[derive(Debug)]
pub struct GitHub {
    client_id: String,
    secret: String,
    http: reqwest::Client,
}

impl GitHub {
    pub fn new(client_id: String, secret: String) -> GitHub {
        GitHub {
            client_id,
            secret,
            http: http_client(),
        }
    }
}

#[derive(Deserialize)]
struct Token {
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct Viewer {
    id: u64,
    login: String,
    name: Option<String>,
}

impl Provider for GitHub {
    fn name(&self) -> &'static str {
        "github"
    }

    fn label(&self) -> &'static str {
        "GitHub"
    }

    fn authorize_url(&self, state: &str, _challenge: &str, redirect_uri: &str) -> String {
        with_query(
            "https://github.com/login/oauth/authorize",
            &[
                ("client_id", &self.client_id),
                ("redirect_uri", redirect_uri),
                ("scope", "read:user"),
                ("state", state),
            ],
        )
    }

    fn identify<'a>(&'a self, code: &'a str, _: &'a str, redirect_uri: &'a str) -> Pending<'a> {
        Box::pin(async move {
            let token: Token = self
                .http
                .post("https://github.com/login/oauth/access_token")
                .header("accept", "application/json")
                .form(&[
                    ("client_id", self.client_id.as_str()),
                    ("client_secret", self.secret.as_str()),
                    ("code", code),
                    ("redirect_uri", redirect_uri),
                ])
                .send()
                .await
                .map_err(|e| format!("GitHub token: {}", e.without_url()))?
                .json()
                .await
                .map_err(|_| "GitHub token: an unreadable answer".to_owned())?;
            let access = token
                .access_token
                .ok_or_else(|| "GitHub refused the code".to_owned())?;
            let viewer: Viewer = self
                .http
                .get("https://api.github.com/user")
                .bearer_auth(access)
                .header("accept", "application/vnd.github+json")
                .send()
                .await
                .map_err(|e| format!("GitHub user: {}", e.without_url()))?
                .json()
                .await
                .map_err(|_| "GitHub user: an unreadable answer".to_owned())?;
            Ok(Identity {
                provider: "github".into(),
                subject: viewer.id.to_string(),
                login: viewer.login,
                name: viewer.name,
            })
        })
    }
}
