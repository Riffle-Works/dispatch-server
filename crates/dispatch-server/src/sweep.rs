//! The server's own rounds: marking silent devices in each team's line,
//! naming each team's lead again, and once an hour deleting run logs past
//! their 30 days and expired browser sessions and device sign-in codes.

use std::sync::Arc;
use std::time::Duration;

use crate::app::App;
use crate::home::Fact;

/// How often to look, given the silence limit: a quarter of it, between a
/// quarter second and five seconds.
pub fn tick(silence_ms: i64) -> Duration {
    let ms = (silence_ms / 4).clamp(250, 5_000);
    Duration::from_millis(u64::try_from(ms).unwrap_or(5_000))
}

/// One round over every open home.
pub fn round(app: &App, sweep_runs: bool) {
    let now = app.clock.now();
    if sweep_runs {
        let _ = app.accounts.sweep_expired();
    }
    for home in app.homes.opened() {
        let silent = home
            .parts
            .presence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .newly_silent(now, app.config.silence_ms);
        for (row, last_ms) in silent {
            let account = app
                .accounts
                .device_by_row(row)
                .ok()
                .flatten()
                .map(|d| d.id)
                .unwrap_or_default();
            let keys = home.keys_devices(row).unwrap_or_default();
            let _ = home.parts.fact(&Fact::Silent {
                account,
                keys,
                last_ms,
            });
        }
        let _ = crate::lead::review(app, &home);
        if sweep_runs {
            let _ = home
                .kernel
                .write(|w| crate::home::sweep_runs(w.conn(), now));
        }
    }
}

/// Run rounds until the task is dropped. Run logs are swept once an hour.
pub async fn run(app: Arc<App>) {
    let every = tick(app.config.silence_ms);
    let mut last_runs = 0_i64;
    loop {
        tokio::time::sleep(every).await;
        let now = app.clock.now();
        let sweep_runs = now - last_runs > 3_600_000;
        if sweep_runs {
            last_runs = now;
        }
        let app = app.clone();
        let _ = tokio::task::spawn_blocking(move || round(&app, sweep_runs)).await;
    }
}
