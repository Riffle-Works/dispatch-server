//! Device sign-in in one click: the code survives signing in, a person
//! with no team makes one as they approve, and a core joining through a
//! team invite brings its person into that team as they approve.

use keys::invite::{InvitePayload, InviteSecret};
use keys::roster::Credential;
use serde_json::{Value, json};

use crate::core::connect;
use crate::link::host;
use crate::support::{Browser, Server};

/// A core asks for a code, carrying an invite id or not.
async fn code(server: &Server, invite: Option<&str>) -> Value {
    let mut body = json!({ "client": "laptop" });
    if let Some(id) = invite {
        body["invite"] = json!(id);
    }
    reqwest::Client::new()
        .post(server.url("/api/device/code"))
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn claim(server: &Server, code: &Value) -> Value {
    reqwest::Client::new()
        .post(server.url("/api/device/token"))
        .json(&json!({ "deviceCode": code["deviceCode"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// Sign in through the fake provider, ending wherever `next` says.
async fn sign_in_to(browser: &mut Browser, login: &str, next: &str) -> String {
    let start = browser
        .get(&format!(
            "/auth/github?next={}",
            dispatch_server::auth::encode(next)
        ))
        .await;
    let to = start.location.unwrap();
    let state = to.split("state=").nth(1).unwrap().to_owned();
    let back = format!("/auth/github/callback?state={state}&code={login}:{login}");
    browser.get(&back).await.location.unwrap()
}

#[tokio::test]
async fn signing_in_from_the_device_page_comes_back_with_the_code() {
    let server = Server::start().await;
    let mut ada = server.browser();
    let page = ada.get("/device?code=WXYZ-2345").await;
    let to = page.location.unwrap();
    assert!(to.starts_with("/?next="), "{to}");
    assert!(to.contains("WXYZ-2345"), "the code rides along: {to}");
    let next = to.trim_start_matches("/?next=");
    let next = String::from_utf8(
        next.split('%')
            .enumerate()
            .flat_map(|(i, part)| {
                if i == 0 {
                    part.as_bytes().to_vec()
                } else {
                    let mut out = vec![u8::from_str_radix(&part[..2], 16).unwrap()];
                    out.extend_from_slice(&part.as_bytes()[2..]);
                    out
                }
            })
            .collect(),
    )
    .unwrap();
    assert_eq!(next, "/device?code=WXYZ-2345");
    let landed = sign_in_to(&mut ada, "ada", &next).await;
    assert_eq!(landed, "/device?code=WXYZ-2345");
}

#[tokio::test]
async fn a_person_with_no_team_makes_one_and_approves_in_one_step() {
    let server = Server::start().await;
    let mut ada = server.browser();
    ada.sign_in("github", "ada", "ada").await;
    let code = code(&server, None).await;
    let user_code = code["userCode"].as_str().unwrap().to_owned();
    let page = ada.get(&format!("/device?code={user_code}")).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(
        page.body.contains("Create team and approve"),
        "{}",
        page.body
    );
    assert!(page.body.contains("ada&#39;s team") || page.body.contains("ada's team"));
    let done = ada
        .post(
            "/device",
            &[
                ("code", &user_code),
                ("action", "create"),
                ("name", "Ships"),
            ],
        )
        .await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body.contains("Go back to Dispatch"), "{}", done.body);
    let token = claim(&server, &code).await;
    assert_eq!(token["status"], "ok", "{token}");
    let teams = server
        .running
        .app
        .accounts
        .teams_of(&user_id(&server, "ada"))
        .unwrap();
    assert_eq!(teams.len(), 1);
    assert_eq!(teams[0].0.name, "Ships");
    assert_eq!(token["team"], teams[0].0.id.as_str());
}

#[tokio::test]
async fn one_team_needs_no_picking() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let code = code(&server, None).await;
    let user_code = code["userCode"].as_str().unwrap().to_owned();
    let page = ships.admin.get(&format!("/device?code={user_code}")).await;
    assert!(!page.body.contains("<select"), "{}", page.body);
    let done = ships
        .admin
        .post("/device", &[("code", &user_code), ("action", "approve")])
        .await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(claim(&server, &code).await["team"], ships.id.as_str());
}

#[tokio::test]
async fn a_core_joining_with_an_invite_brings_its_person_into_that_team() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let secret = InviteSecret::generate();
    let expires_ms = kernel::now_ms() + 3_600_000;
    let payload = InvitePayload {
        team: a.team.clone(),
        keys: vec![keys::b64(a.key.bytes())],
        credential: Credential::new(&a.team, &secret.id(), expires_ms, &a.member.keys),
    };
    a.link
        .call(
            "team.putInvite",
            json!({ "team": a.team, "id": secret.id(), "sealed": secret.seal(&payload).unwrap(),
                    "expiresMs": expires_ms }),
        )
        .await
        .unwrap();

    let mut bob = server.browser();
    bob.sign_in("github", "bob", "bob").await;
    let code = code(&server, Some(&secret.id())).await;
    let user_code = code["userCode"].as_str().unwrap().to_owned();
    let page = bob.get(&format!("/device?code={user_code}")).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("Join Ships"), "{}", page.body);
    let done = bob
        .post("/device", &[("code", &user_code), ("action", "approve")])
        .await;
    assert_eq!(done.status, 200, "{}", done.body);
    let token = claim(&server, &code).await;
    assert_eq!(token["status"], "ok", "{token}");
    assert_eq!(token["team"], ships.id.as_str());
    let bob_id = user_id(&server, "bob");
    assert!(
        server
            .running
            .app
            .accounts
            .role(&ships.id, &bob_id)
            .unwrap()
            .is_some()
    );

    // The token opens Ships' home, where the invite waits.
    let mut joiner = connect(&server.running.url(), token["token"].as_str().unwrap())
        .await
        .unwrap();
    joiner
        .call("team.takeInvite", json!({ "id": secret.id() }))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_code_cannot_be_approved_for_a_team_its_person_is_not_in() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut bob = server.browser();
    bob.sign_in("github", "bob", "bob").await;
    let boats = bob.create_team("Boats").await;

    // No invite: naming Ships in the form does not put bob's device there.
    let plain = code(&server, None).await;
    let user_code = plain["userCode"].as_str().unwrap().to_owned();
    let page = bob
        .post(
            "/device",
            &[
                ("code", &user_code),
                ("team", &ships.id),
                ("action", "approve"),
            ],
        )
        .await;
    assert_ne!(page.status, 200);
    assert_eq!(claim(&server, &plain).await["status"], "pending");

    // An invite id the server never filed: told it expired, approves nothing.
    let unknown = code(&server, Some("no-such-invite")).await;
    let user_code = unknown["userCode"].as_str().unwrap().to_owned();
    let page = bob.get(&format!("/device?code={user_code}")).await;
    assert!(page.body.contains("expired"), "{}", page.body);
    let page = bob
        .post(
            "/device",
            &[
                ("code", &user_code),
                ("action", "approve"),
                ("team", &boats),
            ],
        )
        .await;
    assert_ne!(page.status, 200, "{}", page.body);
    assert_eq!(claim(&server, &unknown).await["status"], "pending");

    // The create action is only for a person with no team.
    let page = bob
        .post(
            "/device",
            &[("code", &user_code), ("action", "create"), ("name", "More")],
        )
        .await;
    assert_ne!(page.status, 200, "{}", page.body);
}

fn user_id(server: &Server, login: &str) -> String {
    // Signing in again as the same identity answers the same person.
    let identity = dispatch_server::accounts::Identity {
        provider: "github".into(),
        subject: login.into(),
        login: login.into(),
        name: None,
    };
    server.running.app.accounts.sign_in(&identity).unwrap().id
}
