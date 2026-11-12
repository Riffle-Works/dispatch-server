//! The one listener: the website, the device sign-in API and the link, all
//! on one port behind whatever terminates TLS.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub mod limits;

use crate::Config;
use crate::app::{App, Deps};

/// A server that is listening.
#[derive(Debug)]
pub struct Running {
    pub addr: SocketAddr,
    pub app: Arc<App>,
    pub task: JoinHandle<std::io::Result<()>>,
    sweeper: JoinHandle<()>,
}

impl Running {
    /// `http://<addr>`, for tests and the log.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
        self.sweeper.abort();
    }
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .merge(crate::web::routes())
        .merge(crate::link::routes())
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            limits::guard,
        ))
        .layer(axum::extract::DefaultBodyLimit::max(limits::MAX_BODY))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app)
}

/// Open the data directory, bind and serve until the task is dropped or
/// fails.
pub async fn start(config: Config, deps: Deps) -> Result<Running, String> {
    let listener = TcpListener::bind((config.bind.as_str(), config.port))
        .await
        .map_err(|e| format!("listen: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = App::open(config, deps)?;
    let routes = router(app.clone());
    let service = routes.into_make_service_with_connect_info::<SocketAddr>();
    let task = tokio::spawn(async move { axum::serve(listener, service).await });
    let sweeper = tokio::spawn(crate::sweep::run(app.clone()));
    Ok(Running {
        addr,
        app,
        task,
        sweeper,
    })
}
