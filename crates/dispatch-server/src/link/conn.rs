//! One core's connection: rate-limited, checked against its device token on
//! every message, answering from its team's home, and forwarding what the
//! home announces.

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use kernel::methods::{Caller, Transport};
use kernel::rpc::{self, ErrorKind, RpcError};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::bucket::Bucket;
use super::prove::{self, Challenge, Proof};
use crate::accounts::Device;
use crate::app::App;
use crate::home::{Fact, Home, Notice, SUBMIT_MANY};
use crate::log::{Field, line};

/// Methods that change what the home stores. A team whose hosted service is
/// paused may still read, export and manage its devices, not add content.
const CONTENT_WRITES: &[&str] = &[
    "sealed.create",
    "sealed.submit",
    SUBMIT_MANY,
    "sealed.putSnapshot",
    "sealed.putAbout",
    "runlog.append",
    "team.putInvite",
];

/// Whether a method is one the home answers.
fn home_method(method: &str) -> bool {
    ["team.", "sealed.", "runlog.", "line."]
        .iter()
        .any(|p| method.starts_with(p))
}

/// How many changes a `sealed.submitMany` carries; none for other methods.
fn changes_in(method: &str, params: &Value) -> Option<u32> {
    let changes = params.get("changes").filter(|_| method == SUBMIT_MANY)?;
    Some(u32::try_from(changes.as_array()?.len()).unwrap_or(u32::MAX))
}

/// A method's answer: a result made here, or the home's whole response
/// (none for a notification).
enum Answered {
    Here(Value),
    Home(Option<Value>),
}

/// What one message from the core leads to.
enum Step {
    Answer(Option<Value>),
    Close(Value),
}

/// `presence.willing`'s params.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Willing {
    /// The key team, as cores know it.
    team: String,
    willing: bool,
}

struct Conn {
    app: Arc<App>,
    device: Device,
    home: Arc<Home>,
    bucket: Bucket,
    /// The challenge `link.challenge` gave, until answered.
    challenge: Option<Challenge>,
    /// The key device this connection proved it holds.
    proved: Option<String>,
}

pub async fn serve(app: Arc<App>, device: Device, home: Arc<Home>, socket: WebSocket) {
    let (mut sink, mut source) = socket.split();
    let mut notices = home.parts.hub.subscribe();
    let now = app.clock.now();
    let (per_s, burst) = (app.config.rate_per_s, app.config.rate_burst);
    let mut conn = Conn {
        bucket: Bucket::new(per_s, burst, now),
        app,
        device,
        home,
        challenge: None,
        proved: None,
    };
    loop {
        tokio::select! {
            frame = source.next() => {
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text.to_string(),
                    Some(Ok(Message::Binary(bytes))) => String::from_utf8_lossy(&bytes).into_owned(),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                };
                match conn.receive(text).await {
                    Step::Answer(Some(answer)) => {
                        if sink.send(Message::text(answer.to_string())).await.is_err() {
                            break;
                        }
                    }
                    Step::Answer(None) => {}
                    Step::Close(last) => {
                        let _ = sink.send(Message::text(last.to_string())).await;
                        break;
                    }
                }
            }
            notice = notices.recv() => match notice {
                Ok(Notice::Text(text)) => {
                    if sink.send(Message::text(text)).await.is_err() {
                        break;
                    }
                }
                Ok(Notice::Kick(row)) if row == conn.device.row || row == -1 => break,
                Ok(Notice::Kick(_)) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
        }
    }
    let _ = sink.close().await;
    line("link.close", &[("device", Field::Word(&conn.device.id))]);
}

impl Conn {
    async fn receive(&mut self, text: String) -> Step {
        let started = self.app.clock.now();
        let request = match rpc::parse_request(&text) {
            Ok(request) => request,
            Err(bad) => return Step::Answer(Some(rpc::response_err(bad.id.as_ref(), &bad.error))),
        };
        // A run of changes costs what they would cost one by one, so it is no
        // way round the limit. More than a burst holds could never be paid
        // for: it costs the whole burst, and `call` refuses it.
        let changes = changes_in(&request.method, &request.params);
        let burst = self.app.config.rate_burst;
        let cost = changes.unwrap_or(1).clamp(1, burst.max(1));
        if !self.bucket.take_many(cost, started) {
            let slow = RpcError::new(ErrorKind::Unavailable, "too many messages; slow down")
                .hint("Wait a second and try again.");
            return Step::Answer(request.id.map(|id| rpc::response_err(Some(&id), &slow)));
        }
        if !self
            .app
            .accounts
            .device_live(self.device.row)
            .unwrap_or(false)
        {
            let gone = RpcError::new(ErrorKind::Forbidden, "this device was signed out")
                .hint("Sign the core in again with `dispatch-server login`.");
            return Step::Close(rpc::response_err(request.id.as_ref(), &gone));
        }
        self.seen(started);
        let method = request.method.clone();
        let outcome = self.call(&method, &text, request.params).await;
        // A run that stopped at a refused change is logged as that refusal,
        // as the change would be on its own.
        let stopped = match &outcome {
            Ok(Answered::Home(Some(a))) if changes.is_some() => a["result"].get("error"),
            _ => None,
        }
        .map(RpcError::from_json);
        let kind = match (&outcome, &stopped) {
            (Err(e), _) | (_, Some(e)) => e.kind.as_str(),
            _ => "ok",
        };
        let mut fields = vec![
            ("team", Field::Word(&self.device.team)),
            (
                "method",
                Field::Word(if self.known(&method) {
                    &method
                } else {
                    "unknown"
                }),
            ),
            (
                "bytes",
                Field::Num(i64::try_from(text.len()).unwrap_or(i64::MAX)),
            ),
            ("outcome", Field::Word(kind)),
            ("ms", Field::Num(self.app.clock.now() - started)),
        ];
        if let Some(n) = changes {
            fields.push(("changes", Field::Num(n.into())));
        }
        line("rpc", &fields);
        let Some(id) = request.id else {
            return Step::Answer(None);
        };
        Step::Answer(Some(match outcome {
            Ok(Answered::Here(result)) => rpc::response_ok(&id, &result),
            Ok(Answered::Home(Some(answer))) => answer,
            Ok(Answered::Home(None)) => rpc::response_ok(&id, &Value::Null),
            Err(error) => rpc::response_err(Some(&id), &error),
        }))
    }

    /// Note the device spoke; on its first word after silence, say so in
    /// the line.
    fn seen(&self, now: i64) {
        let fresh = self
            .home
            .parts
            .presence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .touch(self.device.row, now);
        if fresh {
            let _ = self.app.accounts.touch_device(self.device.row, now);
            let keys = self.home.keys_devices(self.device.row).unwrap_or_default();
            let _ = self.home.parts.fact(&Fact::Connected {
                account: self.device.id.clone(),
                keys,
            });
            let _ = crate::lead::review(&self.app, &self.home);
        }
    }

    /// Answer a method: a few here, the rest from the team's home.
    async fn call(
        &mut self,
        method: &str,
        text: &str,
        params: Value,
    ) -> Result<Answered, RpcError> {
        match method {
            "link.challenge" => {
                let challenge = Challenge::new(self.app.clock.now());
                let answer = challenge.to_value(&self.device.id, &self.device.team);
                self.challenge = Some(challenge);
                return Ok(Answered::Here(answer));
            }
            "link.prove" => return self.prove(params).map(Answered::Here),
            "presence.willing" => return self.willing(params).map(Answered::Here),
            "device.leave" => return self.leave().map(Answered::Here),
            "core.status" => return Ok(Answered::Here(self.status())),
            "machine.whoami" => return Ok(Answered::Here(json!({ "id": self.app.server_id }))),
            "server.standing" => {
                return Ok(Answered::Here(self.app.standing_value(&self.device.team)?));
            }
            m if home_method(m) => {}
            m => {
                return Err(RpcError::new(
                    ErrorKind::MethodNotFound,
                    format!("no method `{m}` on this server"),
                ));
            }
        }
        if CONTENT_WRITES.contains(&method) {
            self.app.may_write(&self.device.team)?;
        }
        let most = self.app.config.rate_burst;
        if changes_in(method, &params).is_some_and(|n| n > most) {
            return Err(RpcError::invalid_params(format!(
                "at most {most} changes in one call"
            )));
        }
        let home = self.home.clone();
        let caller = Caller::session(Transport::WebSocket, self.device.row);
        let text = text.to_owned();
        let answer = tokio::task::spawn_blocking(move || home.kernel.handle(caller, &text, None))
            .await
            .map_err(|_| RpcError::internal("the home's worker stopped"))?;
        match answer {
            Some(a) if a.get("error").is_some() => Err(RpcError::from_json(&a["error"])),
            other => {
                self.file_invite(method, &params);
                Ok(Answered::Home(other))
            }
        }
    }

    /// Note which of this server's teams a core invite belongs to, so a
    /// core joining with it can sign in to that team; forget it once taken.
    /// Best effort: the invite itself is in the home either way.
    fn file_invite(&self, method: &str, params: &Value) {
        let Some(id) = params.get("id").and_then(Value::as_str) else {
            return;
        };
        let accounts = &self.app.accounts;
        let _ = match method {
            "team.putInvite" => params
                .get("expiresMs")
                .and_then(Value::as_i64)
                .map(|expires| {
                    accounts.file_core_invite(id, &self.device.team, &self.device.user, expires)
                }),
            "team.takeInvite" => Some(accounts.forget_core_invite(id, &self.device.team)),
            _ => None,
        };
    }
    /// Bind the key device that signed this connection's challenge.
    fn prove(&mut self, params: Value) -> Result<Value, RpcError> {
        let challenge = prove::spend(&mut self.challenge, self.app.clock.now())?;
        let proof: Proof = serde_json::from_value(params)
            .map_err(|e| RpcError::invalid_params(format!("link.prove: {e}")))?;
        let message = prove::message(&challenge.nonce, &self.device.id, &self.device.team);
        self.home
            .bind_proven(self.device.row, &proof.device, &message, &proof.sig)?;
        self.proved = Some(proof.device.clone());
        // The line said this device connected on its first word, before it
        // proved a key device; say it again now that the keys are known, so
        // teammates see it.
        let keys = self.home.keys_devices(self.device.row).unwrap_or_default();
        let _ = self.home.parts.fact(&Fact::Connected {
            account: self.device.id.clone(),
            keys,
        });
        self.say_who_else_is_connected();
        Ok(json!({ "bound": proof.device }))
    }

    /// A device that just proved its key may have joined after the others
    /// connected, and the line only says who connected as it happens: say
    /// each other connected device again, so it sees them too.
    fn say_who_else_is_connected(&self) {
        let rows = self
            .home
            .parts
            .presence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .connected();
        let Ok(devices) = self.app.accounts.devices_of(&self.device.team) else {
            return;
        };
        for d in devices
            .iter()
            .filter(|d| d.row != self.device.row && rows.contains(&d.row))
        {
            let keys = self.home.keys_devices(d.row).unwrap_or_default();
            if keys.is_empty() {
                continue;
            }
            let _ = self.home.parts.fact(&Fact::Connected {
                account: d.id.clone(),
                keys,
            });
        }
    }

    /// This device leaves its team: it is signed out as its person would
    /// sign it out on the website, and the line names its key devices
    /// (`device.revoked`) so the teammates start a new epoch without it.
    fn leave(&mut self) -> Result<Value, RpcError> {
        self.app
            .revoke_device(&self.device.team, &self.device.id, &self.device.user)?;
        Ok(json!({ "left": true }))
    }

    /// Note whether this core's Overseer is willing to lead its key team,
    /// held against the key device this connection proved, and choose the
    /// team's lead again.
    fn willing(&mut self, params: Value) -> Result<Value, RpcError> {
        let p: Willing = serde_json::from_value(params)
            .map_err(|e| RpcError::invalid_params(format!("presence.willing: {e}")))?;
        if self.home.parts.keys_team()?.as_deref() != Some(p.team.as_str()) {
            return Err(RpcError::not_found("this server does not host that team"));
        }
        let key = self.proved.clone().ok_or_else(|| {
            RpcError::new(
                ErrorKind::Forbidden,
                "prove this connection's key device first (`link.prove`)",
            )
        })?;
        self.home
            .parts
            .presence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_willing(self.device.row, &key, p.willing);
        crate::lead::review(&self.app, &self.home)?;
        Ok(json!({ "willing": p.willing }))
    }

    /// Whether a method name is one this server serves, so an unknown one
    /// is logged as `unknown` and never as what the caller typed.
    fn known(&self, method: &str) -> bool {
        matches!(
            method,
            "core.status"
                | "machine.whoami"
                | "server.standing"
                | "link.challenge"
                | "link.prove"
                | "presence.willing"
                | "device.leave"
        ) || self.home.kernel.table().get(method).is_some()
    }

    fn status(&self) -> Value {
        json!({
            "name": "dispatch-server",
            "version": env!("CARGO_PKG_VERSION"),
            "session": "server",
            "pid": 0,
            "startedAtMs": self.app.started_ms,
            "seq": 0,
        })
    }
}
