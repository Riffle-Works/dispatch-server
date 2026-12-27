//! What every request handler shares, and the actions that touch both the
//! account database and a team's home.

use std::sync::Arc;

use kernel::rpc::RpcError;
use serde_json::{Value, json};

use crate::accounts::Accounts;
use crate::auth::Providers;
use crate::billing::record::Change;
use crate::billing::{Billing, Standing, billed_seats};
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
    pub billing: Option<Arc<dyn Billing>>,
    /// What `machine.whoami` answers: this server's id.
    pub server_id: String,
    pub started_ms: i64,
    /// Per-address rate limits on the sign-in and device endpoints.
    pub knocks: crate::http::limits::Knocks,
}

/// What a test (or `main`) supplies besides the config: the sign-in
/// providers and the clock.
#[derive(Debug, Clone)]
pub struct Deps {
    pub providers: Providers,
    pub clock: Clock,
    /// The payment provider; `None` on a self-hosted server.
    pub billing: Option<Arc<dyn Billing>>,
}

impl Deps {
    /// The real providers configured in the environment, the system clock.
    pub fn from_env() -> Deps {
        Deps {
            providers: Providers::from_env(),
            clock: Clock::system(),
            billing: crate::billing::stripe::Stripe::from_env()
                .map(|s| Arc::new(s) as Arc<dyn Billing>),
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
            knocks: crate::http::limits::Knocks::default(),
            config,
            accounts,
            server_id,
            providers: deps.providers,
            billing: deps.billing,
            clock: deps.clock,
        }))
    }

    /// Whether the server is reached over https, so cookies are `Secure`.
    pub fn secure(&self) -> bool {
        self.config.public_url.starts_with("https://")
    }

    /// Close a device's connection and tell the team's line it is gone.
    pub(crate) fn signed_out(
        &self,
        team: &str,
        rows: &[i64],
        fact: impl FnOnce(Vec<String>) -> Fact,
    ) {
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

    /// How a team stands with its seats and payment. Notes when it was
    /// first seen past its seats, so the grace runs from then.
    pub fn standing(&self, team: &str) -> Result<Standing, RpcError> {
        let members = u32::try_from(self.accounts.members(team)?.len()).unwrap_or(u32::MAX);
        let record = self.accounts.billing(team)?;
        let now = self.clock.now();
        let standing = crate::billing::standing(
            self.billing.is_some(),
            members,
            self.config.free_seats,
            &record,
            record.over_since_ms,
            now,
        );
        let over =
            self.billing.is_some() && members > self.config.free_seats.max(record.paid_seats);
        match (over, record.over_since_ms) {
            (true, None) => self.accounts.set_over_since(team, Some(now))?,
            (false, Some(_)) => self.accounts.set_over_since(team, None)?,
            _ => {}
        }
        Ok(standing)
    }

    /// The standing as cores read it (`server.standing`).
    pub fn standing_value(&self, team: &str) -> Result<Value, RpcError> {
        Ok(serde_json::to_value(self.standing(team)?).unwrap_or_else(|_| json!({})))
    }

    /// Refused when the team's hosted service is paused for payment.
    /// Reading, exporting and managing devices never are.
    pub fn may_write(&self, team: &str) -> Result<(), RpcError> {
        match self.standing(team)? {
            Standing::Paused { why, .. } => Err(RpcError::new(
                kernel::rpc::ErrorKind::Forbidden,
                format!("this team's hosted service is paused ({why}); nothing was deleted"),
            )
            .hint("An admin can pay on the team's page, or export the team and host it.")),
            _ => Ok(()),
        }
    }

    /// Set the subscription's seats to the member count, when there is one.
    /// A team back within the free size is set to none: it keeps its
    /// subscription, pays nothing, and is charged again if it grows.
    pub async fn sync_seats(&self, team: &str) -> Result<(), String> {
        let Some(billing) = &self.billing else {
            return Ok(());
        };
        let record = self.accounts.billing(team).map_err(|e| e.message)?;
        let (Some(subscription), Some(item)) = (record.subscription, record.item) else {
            return Ok(());
        };
        let members = self.accounts.members(team).map_err(|e| e.message)?.len();
        let members = u32::try_from(members).unwrap_or(u32::MAX);
        let seats = billed_seats(members, self.config.free_seats);
        if seats == record.paid_seats {
            return Ok(());
        }
        billing.set_seats(&subscription, &item, seats).await
    }
}

impl App {
    /// Delete a team whole: its subscription, its accounts rows and its
    /// home directory, in that order. A live subscription is cancelled at
    /// Stripe first and noted as cancelled here; if Stripe refuses, nothing
    /// is deleted and the admin can try again. A retry after a later
    /// failure does not cancel twice.
    pub async fn delete_team(&self, team: &str) -> Result<(), RpcError> {
        let record = self.accounts.billing(team)?;
        if let (Some(billing), Some(subscription)) = (&self.billing, &record.subscription)
            && record.status != "canceled"
        {
            if billing.cancel(subscription).await.is_err() {
                crate::log::line(
                    "billing.cancel_failed",
                    &[("team", crate::log::Field::Word(team))],
                );
                return Err(RpcError::new(
                    kernel::rpc::ErrorKind::Unavailable,
                    "Stripe did not cancel the team's subscription, so nothing was deleted. \
                     Try again.",
                ));
            }
            self.accounts.apply_billing(&Change::Ended {
                team: team.to_owned(),
            })?;
        }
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
