//! A stand-in for a core: a WebSocket client with a device token, and the
//! key material a member device holds, made with dispatch-core's `keys`.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use keys::device::DeviceKeys;
use keys::roster::{self, Body};
use keys::seal::{Header, Sealed, TeamKey, seal};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A connection to `/link`.
pub struct Link {
    socket: Socket,
    next: i64,
    /// Notifications received while waiting for answers.
    pub notices: Vec<Value>,
}

/// Open `/link` with `token`; the HTTP status when refused.
pub async fn connect(base: &str, token: &str) -> Result<Link, u16> {
    let url = format!("{}/link", base.replacen("http", "ws", 1));
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Ok((socket, _)) => Ok(Link {
            socket,
            next: 0,
            notices: Vec::new(),
        }),
        Err(tokio_tungstenite::tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
        Err(e) => panic!("connect: {e}"),
    }
}

impl Link {
    /// Call a method: its result, or its error object.
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        self.next += 1;
        let id = self.next;
        let req = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.socket
            .send(Message::text(req.to_string()))
            .await
            .map_err(|e| json!({ "closed": e.to_string() }))?;
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(10), self.socket.next())
                .await
                .expect("an answer within 10s");
            let Some(Ok(Message::Text(text))) = frame else {
                return Err(json!({ "closed": true }));
            };
            let msg: Value = serde_json::from_str(&text).unwrap();
            if msg["id"] == id {
                return match msg.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(msg["result"].clone()),
                };
            }
            self.notices.push(msg);
        }
    }

    /// Wait for the server to close this connection.
    pub async fn closed(&mut self) -> bool {
        let wait = async {
            loop {
                match self.socket.next().await {
                    Some(Ok(Message::Text(_))) => {}
                    _ => return true,
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .unwrap_or(false)
    }
}

/// A member device's keys, as its core would hold them.
pub struct Member {
    pub keys: DeviceKeys,
}

impl Member {
    pub fn new() -> Member {
        Member {
            keys: DeviceKeys::generate(),
        }
    }

    pub fn id(&self) -> String {
        self.keys.id()
    }

    /// The founding entry of a new key team, `tm-…`.
    pub fn found(&self, team: &str) -> Value {
        let (_, recovery) = keys::recovery::new_phrase();
        let body = Body::Found {
            team: team.into(),
            founder: self.keys.public("founder"),
            recovery: recovery.public("recovery"),
        };
        serde_json::to_value(roster::sign("", body, &self.keys).unwrap()).unwrap()
    }

    /// Seal `plain` as a change to `project` under `key`.
    pub fn seal(&self, key: &TeamKey, team: &str, project: &str, cid: &str, plain: &[u8]) -> Value {
        let header = Header {
            team: team.into(),
            project: project.into(),
            device: self.id(),
            epoch: 0,
            outer: key.outer_id(cid),
        };
        let sealed: Sealed = seal(key, header, plain, &self.keys).unwrap();
        serde_json::to_value(sealed).unwrap()
    }

    /// Seal a snapshot of `project` at `n`.
    pub fn seal_snapshot(
        &self,
        key: &TeamKey,
        team: &str,
        project: &str,
        n: u64,
        plain: &[u8],
    ) -> Value {
        let header = Header {
            team: team.into(),
            project: project.into(),
            device: self.id(),
            epoch: 0,
            outer: format!("snapshot-{n}"),
        };
        serde_json::to_value(seal(key, header, plain, &self.keys).unwrap()).unwrap()
    }
}

/// A key team id as `team.found` makes them.
pub fn key_team() -> String {
    format!("tm-{}", keys::b64(&keys::random::<6>()))
}

impl Link {
    /// Prove this connection holds `member`'s key device.
    pub async fn prove(&mut self, member: &Member) -> Result<Value, Value> {
        let challenge = self.call("link.challenge", json!({})).await?;
        let sig = member.sign_challenge(&challenge);
        self.call("link.prove", json!({ "device": member.id(), "sig": sig }))
            .await
    }
}

impl Member {
    /// Sign a `link.challenge` answer as this key device.
    pub fn sign_challenge(&self, challenge: &Value) -> String {
        self.keys.sign(&dispatch_server::link::prove::message(
            challenge["nonce"].as_str().unwrap(),
            challenge["accountDevice"].as_str().unwrap(),
            challenge["team"].as_str().unwrap(),
        ))
    }
}
