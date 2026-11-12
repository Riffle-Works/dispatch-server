//! Sign in with Linear: an `OAuth2` app with PKCE (the secret is optional for
//! a public app). The server asks for `read`, reads the viewer's id and name,
//! and revokes the token straight away.
//!
//! Docs: <https://linear.app/developers/oauth-2-0-authentication>.

use serde::Deserialize;
use serde_json::json;

use super::{Pending, Provider, http_client, with_query};
use crate::accounts::Identity;

#[derive(Debug)]
pub struct Linear {
    client_id: String,
    secret: Option<String>,
    http: reqwest::Client,
}

impl Linear {
    pub fn new(client_id: String, secret: Option<String>) -> Linear {
        Linear {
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
struct Answer {
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Data {
    viewer: Viewer,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewer {
    id: String,
    display_name: String,
    name: Option<String>,
}

impl Provider for Linear {
    fn name(&self) -> &'static str {
        "linear"
    }

    fn label(&self) -> &'static str {
        "Linear"
    }

    fn authorize_url(&self, state: &str, challenge: &str, redirect_uri: &str) -> String {
        with_query(
            "https://linear.app/oauth/authorize",
            &[
                ("client_id", &self.client_id),
                ("redirect_uri", redirect_uri),
                ("response_type", "code"),
                ("scope", "read"),
                ("state", state),
                ("code_challenge", challenge),
                ("code_challenge_method", "S256"),
            ],
        )
    }

    fn identify<'a>(
        &'a self,
        code: &'a str,
        verifier: &'a str,
        redirect_uri: &'a str,
    ) -> Pending<'a> {
        Box::pin(async move {
            let mut form = vec![
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri),
                ("client_id", self.client_id.as_str()),
                ("code_verifier", verifier),
            ];
            if let Some(secret) = &self.secret {
                form.push(("client_secret", secret));
            }
            let token: Token = self
                .http
                .post("https://api.linear.app/oauth/token")
                .form(&form)
                .send()
                .await
                .map_err(|e| format!("Linear token: {}", e.without_url()))?
                .json()
                .await
                .map_err(|_| "Linear token: an unreadable answer".to_owned())?;
            let access = token
                .access_token
                .ok_or_else(|| "Linear refused the code".to_owned())?;
            let answer = self
                .http
                .post("https://api.linear.app/graphql")
                .bearer_auth(&access)
                .json(&json!({ "query": "{ viewer { id name displayName } }" }))
                .send()
                .await;
            // The token was only for reading who this is.
            let _ = self
                .http
                .post("https://api.linear.app/oauth/revoke")
                .bearer_auth(&access)
                .send()
                .await;
            let answer: Answer = answer
                .map_err(|e| format!("Linear viewer: {}", e.without_url()))?
                .json()
                .await
                .map_err(|_| "Linear viewer: an unreadable answer".to_owned())?;
            let viewer = answer
                .data
                .ok_or_else(|| "Linear did not say who signed in".to_owned())?
                .viewer;
            Ok(Identity {
                provider: "linear".into(),
                subject: viewer.id,
                login: viewer.display_name,
                name: viewer.name,
            })
        })
    }
}
