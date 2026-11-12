//! The Dispatch server: a team's always-on home that cannot read the team's
//! content.
//!
//! It is the blind home of dispatch-core's phase 6, made multi-team and put
//! behind sign-in. Accounts, teams, device sign-in and billing live in
//! `accounts`; each team's sealed home lives in `home`; cores reach their
//! team's home over the WebSocket in `link`; the website is `web`.

pub mod accounts;
pub mod app;
pub mod auth;
pub mod billing;
pub mod bridge;
pub mod cli;
pub mod clock;
pub mod config;
pub mod home;
pub mod http;
pub mod lead;
pub mod link;
pub mod log;
pub mod login;
pub mod ops;
pub mod platform;
pub mod self_service;
pub mod sweep;
pub mod web;

pub use app::{App, Deps};
pub use config::Config;
pub use http::{Running, start};
