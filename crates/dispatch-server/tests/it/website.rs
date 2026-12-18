//! Step 13: the website is sign in, team setup, invite and billing, and a
//! newcomer gets from an invite link to a linked core by following only
//! what its pages show.

use crate::support::Server;

/// The first `href` on a page whose text includes `label`.
fn href(body: &str, label: &str) -> String {
    let at = body
        .find(label)
        .unwrap_or_else(|| panic!("no `{label}` in {body}"));
    let start = body[..at].rfind("href=\"").unwrap() + 6;
    let end = start + body[start..].find('"').unwrap();
    body[start..end].replace("&amp;", "&")
}

/// The `action` of the form whose button says `label`.
fn action(body: &str, label: &str) -> String {
    let at = body
        .find(label)
        .unwrap_or_else(|| panic!("no `{label}` in {body}"));
    let start = body[..at].rfind("action=\"").unwrap() + 8;
    let end = start + body[start..].find('"').unwrap();
    body[start..end].to_owned()
}

#[tokio::test]
async fn a_new_person_goes_from_the_invite_link_to_a_linked_core() {
    let server = Server::start_with(|c| c.public_url = "https://team.example".into()).await;
    let ships = server.team("ada", "Ships").await;
    let mut ada = ships.admin;
    let join = ada.invite(&ships.id).await;

    // The newcomer opens the link and follows the pages.
    let mut cy = server.browser();
    let page = cy.get(&join).await.body;
    assert!(page.contains("You are invited to <b>Ships</b>"), "{page}");
    let sign_in = cy.get(&href(&page, "Sign in</a>")).await.body;
    let provider = href(&sign_in, "Sign in with");
    assert!(provider.starts_with("/auth/github?next="), "{provider}");
    let to_provider = cy.get(&provider).await.location.unwrap();
    let state = to_provider.split("state=").nth(1).unwrap().to_owned();
    let back = cy
        .get(&format!("/auth/github/callback?state={state}&code=99:cy"))
        .await;
    assert_eq!(
        back.location.as_deref(),
        Some(join.as_str()),
        "back to the invite"
    );
    let page = cy.get(&join).await.body;
    let joined = cy.post(&action(&page, "Join the team"), &[]).await;
    let team_page = cy.get(&joined.location.unwrap()).await.body;

    // The team page says exactly how to link a core, with this server's
    // address, and where to approve the code the core prints.
    for step in [
        "dispatch-server login --server https://team.example --token-file",
        "dispatch-core machine add ships --command dispatch-server --command bridge",
        "--command --server --command https://team.example",
        "dispatch-core team",
    ] {
        assert!(team_page.contains(step), "missing `{step}` in {team_page}");
    }
    let device = cy.get("/device?code=BCDF-GHJK").await.body;
    assert!(device.contains("value=\"BCDF-GHJK\""), "{device}");
    // One team: named, nothing to pick.
    assert!(
        device.contains("<b>Ships</b>") && !device.contains("<select"),
        "{device}"
    );
    let token = cy.approve_device(&ships.id, "cy-laptop").await;
    assert!(
        crate::core::connect(&server.running.url(), &token)
            .await
            .is_ok()
    );

    // A member sees no admin controls; no page runs a script.
    assert!(!team_page.contains("Make an invite link"));
    assert!(!team_page.contains("<script"));
    let admin_page = ada.get(&format!("/teams/{}", ships.id)).await.body;
    assert!(admin_page.contains("Make an invite link") && admin_page.contains("Billing"));
}

#[tokio::test]
async fn cookies_are_secure_over_https_and_names_are_escaped() {
    let server = Server::start_with(|c| c.public_url = "https://team.example".into()).await;
    let res = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(server.url("/auth/github?next=/"))
        .send()
        .await
        .unwrap();
    let cookie = res.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("Secure") && cookie.contains("SameSite=Lax")
    );
    let mut ada = server.browser();
    ada.sign_in("github", "1", "ada").await;
    let id = ada.create_team("<b>Ships</b>").await;
    let page = ada.get(&format!("/teams/{id}")).await.body;
    assert!(page.contains("&lt;b&gt;Ships&lt;/b&gt;") && !page.contains("<b>Ships</b>"));
}
