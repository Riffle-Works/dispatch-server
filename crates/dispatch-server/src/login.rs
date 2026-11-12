//! `dispatch-server login`: sign a core in with a code its person approves
//! on the website, and keep the device token in a private file.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

/// Ask for a code, print what to do, and wait for the person to approve it.
/// Writes the token to `token_file` (mode 0600) and returns the team id.
pub async fn run(server: &str, token_file: &Path, client: &str) -> Result<String, String> {
    let server = server.trim_end_matches('/');
    let http = crate::auth::http_client();
    let code: Value = http
        .post(format!("{server}/api/device/code"))
        .json(&json!({ "client": client }))
        .send()
        .await
        .map_err(|e| format!("reach {server}: {}", e.without_url()))?
        .json()
        .await
        .map_err(|_| "the server's answer was not readable".to_owned())?;
    let user_code = code["userCode"].as_str().unwrap_or_default();
    let uri = code["verificationUri"].as_str().unwrap_or_default();
    println!("To sign this core in, open {uri}?code={user_code} and approve code {user_code}.");
    let interval = Duration::from_secs(code["interval"].as_u64().unwrap_or(2).max(1));
    loop {
        tokio::time::sleep(interval).await;
        let answer: Value = http
            .post(format!("{server}/api/device/token"))
            .json(&json!({ "deviceCode": code["deviceCode"] }))
            .send()
            .await
            .map_err(|e| format!("reach {server}: {}", e.without_url()))?
            .json()
            .await
            .map_err(|_| "the server's answer was not readable".to_owned())?;
        match answer["status"].as_str() {
            Some("pending") => {}
            Some("ok") => {
                let token = answer["token"].as_str().unwrap_or_default();
                crate::platform::write_private(token_file, token.as_bytes())
                    .map_err(|e| format!("write {}: {e}", token_file.display()))?;
                let team = answer["team"].as_str().unwrap_or_default().to_owned();
                println!("Signed in to team {team}.");
                return Ok(team);
            }
            Some("denied") => return Err("the code was denied".into()),
            _ => return Err("the code expired; run `dispatch-server login` again".into()),
        }
    }
}
