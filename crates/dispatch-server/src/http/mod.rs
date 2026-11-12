//! The one listener: the website, the device sign-in API and the link, all
//! on one port behind whatever terminates TLS.

use std::net::SocketAddr;

use axum::Router;
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::Config;

/// A server that is listening.
#[derive(Debug)]
pub struct Running {
    pub addr: SocketAddr,
    pub task: JoinHandle<std::io::Result<()>>,
}

impl Running {
    /// `http://<addr>`, for tests and the log.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

fn router() -> Router {
    Router::new().route("/healthz", get(|| async { "ok" }))
}

/// Bind and serve until the task is dropped or fails.
pub async fn start(config: Config) -> std::io::Result<Running> {
    let listener = TcpListener::bind((config.bind.as_str(), config.port)).await?;
    let addr = listener.local_addr()?;
    let app = router();
    let task = tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(Running { addr, task })
}
