//! The Dispatch server: a team's always-on home that cannot read the team's
//! content.
//!
//! It is the blind home of dispatch-core's phase 6, made multi-team and put
//! behind sign-in. Accounts, teams, device sign-in and billing live in
//! `accounts`; each team's sealed home lives in `home`; cores reach their
//! team's home over the WebSocket in `link`; the website is `web`.

pub mod cli;
pub mod config;
pub mod http;

pub use config::Config;
pub use http::{Running, start};
