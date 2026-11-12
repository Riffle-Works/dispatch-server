//! `dispatch-server bridge`: carry a core's pipe to the server's link.
//!
//! A core reaches its other machines through any program that carries its
//! line protocol on stdin and stdout (`machine add --command …`). The bridge
//! is that program for a server: each line from the core becomes one
//! WebSocket text frame to `/link`, signed in with the device token, and
//! each frame back becomes one line. It exists until the core speaks
//! WebSocket itself (`docs/core-changes.md`).

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// The link's URL for a server's address: `https://x` becomes
/// `wss://x/link`.
pub fn link_url(server: &str) -> Result<String, String> {
    let server = server.trim_end_matches('/');
    let ws = if let Some(rest) = server.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = server.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err(format!("`{server}` is not an http(s) address"));
    };
    Ok(format!("{ws}/link"))
}

/// Read a device token from its file.
pub fn read_token(path: &std::path::Path) -> Result<String, String> {
    let token = std::fs::read_to_string(path)
        .map_err(|e| format!("read the token file {}: {e}", path.display()))?;
    let token = token.trim().to_owned();
    if token.is_empty() {
        return Err(format!("the token file {} is empty", path.display()));
    }
    Ok(token)
}

/// Carry stdin and stdout to the server until either side ends.
pub async fn run(server: &str, token: &str) -> Result<(), String> {
    let mut req = link_url(server)?
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let auth = format!("Bearer {token}")
        .parse()
        .map_err(|_| "the token is not a header value".to_owned())?;
    req.headers_mut().insert("authorization", auth);
    let (socket, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| match e {
            tokio_tungstenite::tungstenite::Error::Http(res) if res.status() == 401 => {
                "the server refused this device: sign it in again with `dispatch-server login`"
                    .to_owned()
            }
            e => format!("reach the server: {e}"),
        })?;
    let (mut sink, mut source) = socket.split();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Ok(Some(line)) = line else {
                    let _ = sink.close().await;
                    return Ok(());
                };
                if !line.trim().is_empty() && sink.send(Message::text(line)).await.is_err() {
                    return Err("the server closed the link".into());
                }
            }
            frame = source.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    let mut out = text.to_string();
                    out.push('\n');
                    if stdout.write_all(out.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
                        return Ok(());
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => {
                    return Err("the server closed the link".into());
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_url_follows_the_scheme() {
        assert_eq!(
            link_url("https://app.dispatch.foo/").unwrap(),
            "wss://app.dispatch.foo/link"
        );
        assert_eq!(
            link_url("http://127.0.0.1:9").unwrap(),
            "ws://127.0.0.1:9/link"
        );
        assert!(link_url("ftp://x").is_err());
    }
}
