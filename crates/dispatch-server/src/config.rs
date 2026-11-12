//! The server's settings, read once from the environment.

use std::path::PathBuf;

/// Everything the server reads from its environment.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where the account database and every team's directory live.
    pub data_dir: PathBuf,
    /// The address to listen on: `127.0.0.1` by default, `0.0.0.0` in the
    /// container.
    pub bind: String,
    /// The port; `0` picks a free one (tests).
    pub port: u16,
    /// The origin links and sign-in redirects use, such as
    /// `https://app.dispatch.foo`.
    pub public_url: String,
    /// Offer a sign-in that asks no provider (`DISPATCH_DEV_LOGIN=1`). Never
    /// on a server reached over https.
    pub dev_login: bool,
    /// How long a device may be quiet before the line says it went silent.
    pub silence_ms: i64,
    /// Messages a second a connection may send, and in one burst.
    pub rate_per_s: u32,
    pub rate_burst: u32,
    /// Seats a hosted team has without paying (`DISPATCH_FREE_SEATS`).
    pub free_seats: u32,
    /// Take the caller's address from `X-Forwarded-For`
    /// (`DISPATCH_TRUST_PROXY=1`), as behind the hosting edge.
    pub trust_proxy: bool,
}

impl Config {
    /// A config for `data_dir` on a free local port, as tests use it.
    pub fn local(data_dir: PathBuf) -> Config {
        Config {
            data_dir,
            bind: "127.0.0.1".into(),
            port: 0,
            public_url: "http://127.0.0.1".into(),
            dev_login: false,
            silence_ms: crate::home::presence::SILENCE_MS,
            rate_per_s: 50,
            rate_burst: 200,
            free_seats: 0,
            trust_proxy: false,
        }
    }

    /// Read the environment. Unset values take the defaults a person running
    /// it on their own machine wants.
    pub fn from_env() -> Result<Config, String> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let port = match var("PORT") {
            Some(p) => p.parse().map_err(|_| format!("PORT `{p}` is not a port"))?,
            None => 8080,
        };
        let bind = var("BIND").unwrap_or_else(|| "127.0.0.1".into());
        let public_url = var("PUBLIC_URL")
            .unwrap_or_else(|| format!("http://127.0.0.1:{port}"))
            .trim_end_matches('/')
            .to_owned();
        Ok(Config {
            data_dir: PathBuf::from(var("DATA_DIR").unwrap_or_else(|| "data".into())),
            dev_login: var("DISPATCH_DEV_LOGIN").as_deref() == Some("1")
                && !public_url.starts_with("https://"),
            public_url,
            bind,
            port,
            silence_ms: match var("DISPATCH_SILENCE_MS") {
                Some(v) => v
                    .parse()
                    .map_err(|_| format!("DISPATCH_SILENCE_MS `{v}` is not a number"))?,
                None => crate::home::presence::SILENCE_MS,
            },
            rate_per_s: 50,
            rate_burst: 200,
            free_seats: match var("DISPATCH_FREE_SEATS") {
                Some(v) => v
                    .parse()
                    .map_err(|_| format!("DISPATCH_FREE_SEATS `{v}` is not a number"))?,
                None => 0,
            },
            trust_proxy: var("DISPATCH_TRUST_PROXY").as_deref() == Some("1"),
        })
    }
}
