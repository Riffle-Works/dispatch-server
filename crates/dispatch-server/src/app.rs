//! What every request handler shares.

use std::sync::Arc;

use crate::accounts::Accounts;
use crate::auth::Providers;
use crate::clock::Clock;
use crate::config::Config;

/// The running server's state.
#[derive(Debug)]
pub struct App {
    pub config: Config,
    pub accounts: Accounts,
    pub providers: Providers,
    pub clock: Clock,
}

/// What a test (or `main`) supplies besides the config: the sign-in
/// providers and the clock.
#[derive(Debug, Clone)]
pub struct Deps {
    pub providers: Providers,
    pub clock: Clock,
}

impl Deps {
    /// The real providers configured in the environment, the system clock.
    pub fn from_env() -> Deps {
        Deps {
            providers: Providers::from_env(),
            clock: Clock::system(),
        }
    }
}

impl App {
    pub fn open(config: Config, deps: Deps) -> Result<Arc<App>, String> {
        let accounts =
            Accounts::open(&config.data_dir, deps.clock.clone()).map_err(|e| e.message)?;
        Ok(Arc::new(App {
            config,
            accounts,
            providers: deps.providers,
            clock: deps.clock,
        }))
    }

    /// Whether the server is reached over https, so cookies are `Secure`.
    pub fn secure(&self) -> bool {
        self.config.public_url.starts_with("https://")
    }
}

impl App {
    /// Remove a member: their devices are signed out at once.
    pub fn remove_member(&self, team: &str, user: &str) -> Result<(), kernel::rpc::RpcError> {
        self.accounts.remove_member(team, user)?;
        Ok(())
    }

    /// Sign one device out.
    pub fn revoke_device(
        &self,
        team: &str,
        device: &str,
        by: &str,
    ) -> Result<(), kernel::rpc::RpcError> {
        self.accounts.revoke_device(team, device, by)?;
        Ok(())
    }
}
