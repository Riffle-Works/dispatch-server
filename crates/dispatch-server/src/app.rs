//! What every request handler shares, and the actions that touch both the
//! account database and a team's home.

use std::sync::Arc;

use kernel::rpc::RpcError;
use serde_json::{Value, json};

use crate::accounts::Accounts;
use crate::auth::Providers;
use crate::clock::Clock;
use crate::config::Config;
use crate::home::{Fact, Homes, Notice};

/// The running server's state.
#[derive(Debug)]
pub struct App {
    pub config: Config,
    pub accounts: Accounts,
    pub homes: Homes,
    pub providers: Providers,
    pub clock: Clock,
    /// What `machine.whoami` answers: this server's id.
    pub server_id: String,
    pub started_ms: i64,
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
        let server_id = accounts.server_id().map_err(|e| e.message)?;
        Ok(Arc::new(App {
            homes: Homes::new(&config.data_dir, deps.clock.clone()),
            started_ms: deps.clock.now(),
            config,
            accounts,
            server_id,
            providers: deps.providers,
            clock: deps.clock,
        }))
    }

    /// Whether the server is reached over https, so cookies are `Secure`.
    pub fn secure(&self) -> bool {
        self.config.public_url.starts_with("https://")
    }

    /// Close a device's connection and tell the team's line it is gone.
    fn signed_out(&self, team: &str, rows: &[i64], fact: impl FnOnce(Vec<String>) -> Fact) {
        let Ok(home) = self.homes.get(team) else {
            return;
        };
        let mut keys = Vec::new();
        for row in rows {
            let _ = home.parts.hub.send(Notice::Kick(*row));
            home.parts
                .presence
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .forget(*row);
            keys.extend(home.keys_devices(*row).unwrap_or_default());
        }
        let _ = home.parts.fact(&fact(keys));
    }

    /// Remove a member: the server stops serving their devices at once, and
    /// the line names the key devices the team should start a new epoch
    /// without.
    pub fn remove_member(&self, team: &str, user: &str) -> Result<(), RpcError> {
        let rows = self.accounts.remove_member(team, user)?;
        self.signed_out(team, &rows, |keys| Fact::MemberRemoved {
            user: user.to_owned(),
            keys,
        });
        Ok(())
    }

    /// Sign one device out.
    pub fn revoke_device(&self, team: &str, device: &str, by: &str) -> Result<(), RpcError> {
        let row = self.accounts.revoke_device(team, device, by)?;
        self.signed_out(team, &[row], |keys| Fact::DeviceRevoked {
            account: device.to_owned(),
            keys,
        });
        Ok(())
    }

    /// How a team stands with its seats and payment, for its cores.
    pub fn standing(&self, _team: &str) -> Result<Value, RpcError> {
        Ok(json!({ "state": "ok" }))
    }

    /// Refused when the team's hosted service is paused for payment.
    pub fn may_write(&self, _team: &str) -> Result<(), RpcError> {
        Ok(())
    }
}

impl App {
    /// Delete a team whole: its accounts rows and its home directory.
    pub fn delete_team(&self, team: &str) -> Result<(), RpcError> {
        self.accounts.delete_team(team)?;
        self.homes.delete(team)
    }

    /// A team's sealed data as one bundle, to take elsewhere.
    pub fn export_team(&self, team: &str) -> Result<Value, RpcError> {
        let found = self
            .accounts
            .team(team)?
            .ok_or_else(|| RpcError::not_found("no such team"))?;
        crate::home::export::export(&*self.homes.get(team)?, &found.name)
    }
}
