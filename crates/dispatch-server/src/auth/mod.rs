//! Signing in with GitHub or Linear.
//!
//! Each provider is a [`Provider`]: where to send the browser, and how to
//! turn the code it comes back with into an [`Identity`]. The real ones
//! (`github`, `linear`) call the providers' APIs; tests and a local server
//! use `fake`, which calls nothing.

pub mod fake;
pub mod github;
pub mod linear;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use base64::Engine;
use sha2::{Digest, Sha256};

use crate::accounts::Identity;

/// A future a provider returns; boxed so providers can sit behind `dyn`.
pub type Pending<'a> = Pin<Box<dyn Future<Output = Result<Identity, String>> + Send + 'a>>;

/// One way to sign in.
pub trait Provider: Send + Sync + std::fmt::Debug {
    /// `github` or `linear`: the path word and the identity's provider.
    fn name(&self) -> &'static str;
    /// What the sign-in button says.
    fn label(&self) -> &'static str;
    /// Where to send the browser. `challenge` is the PKCE S256 challenge.
    fn authorize_url(&self, state: &str, challenge: &str, redirect_uri: &str) -> String;
    /// Trade the code the browser came back with for who signed in.
    fn identify<'a>(
        &'a self,
        code: &'a str,
        verifier: &'a str,
        redirect_uri: &'a str,
    ) -> Pending<'a>;
}

/// The providers this server offers, by name.
#[derive(Debug, Clone, Default)]
pub struct Providers(BTreeMap<&'static str, Arc<dyn Provider>>);

impl Providers {
    #[must_use]
    pub fn with(mut self, provider: Arc<dyn Provider>) -> Providers {
        self.0.insert(provider.name(), provider);
        self
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Provider>> {
        self.0.get(name)
    }

    pub fn all(&self) -> impl Iterator<Item = &Arc<dyn Provider>> {
        self.0.values()
    }

    /// The real providers whose apps are configured in the environment.
    pub fn from_env() -> Providers {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let mut providers = Providers::default();
        if let (Some(id), Some(secret)) = (var("GITHUB_CLIENT_ID"), var("GITHUB_CLIENT_SECRET")) {
            providers = providers.with(Arc::new(github::GitHub::new(id, secret)));
        }
        if let Some(id) = var("LINEAR_CLIENT_ID") {
            providers = providers.with(Arc::new(linear::Linear::new(
                id,
                var("LINEAR_CLIENT_SECRET"),
            )));
        }
        providers
    }
}

/// The PKCE S256 challenge for a verifier (RFC 7636).
pub fn challenge_of(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// `base?k=v&…` with each value percent-encoded.
pub fn with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    let query: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect();
    format!("{base}?{}", query.join("&"))
}

/// Percent-encode everything but unreserved characters.
pub fn encode(value: &str) -> String {
    use std::fmt::Write as _;
    value.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// The HTTP client the real providers and Stripe share: rustls, a timeout,
/// no redirects.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("dispatch-server")
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("a client with default TLS")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc_7636_appendix_b() {
        assert_eq!(
            challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(with_query("u", &[("a", "b c/")]), "u?a=b%20c%2F");
    }
}
