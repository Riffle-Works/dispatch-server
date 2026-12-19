//! Steps 2–4 over HTTP: sign in two ways to one account, teams and invites,
//! device sign-in with a code a person approves.

use crate::support::Server;

#[tokio::test]
async fn signing_in_two_ways_lands_on_one_account() {
    let server = Server::start().await;
    let mut ada = server.browser();
    let signed = ada.sign_in("github", "17", "ada").await;
    assert_eq!(signed.location.as_deref(), Some("/"));
    assert!(ada.get("/").await.body.contains("Signed in as <b>@ada</b>"));
    // Linking Linear while signed in: "Also sign in with" on her page.
    assert!(ada.get("/").await.body.contains("/auth/linear?link=1"));
    ada.link_sign_in("linear", "uuid-1", "Ada Lovelace").await;
    assert!(ada.get("/").await.body.contains("github, linear"));
    ada.post("/auth/logout", &[]).await;
    assert!(ada.get("/").await.body.contains("Sign in with"));

    // Linear alone now lands on the same account.
    ada.sign_in("linear", "uuid-1", "someone-else").await;
    let home = ada.get("/").await.body;
    assert!(home.contains("Signed in as <b>@ada</b>"), "{home}");

    // A forged state is refused.
    let mut eve = server.browser();
    eve.get("/auth/github?next=/").await;
    let forged = eve.get("/auth/github/callback?state=x&code=1:eve").await;
    assert_eq!(forged.status, 400);
    assert!(server.data.path().join("accounts.db").exists());
}

#[tokio::test]
async fn a_second_person_signing_in_on_the_same_browser_gets_their_own_account() {
    let server = Server::start().await;
    let mut shared = server.browser();
    shared.sign_in("github", "1", "ada").await;
    // Bob signs in on the browser Ada left signed in.
    shared.sign_in("linear", "uuid-bob", "bob").await;
    let home = shared.get("/").await.body;
    assert!(home.contains("Signed in as <b>@bob</b>"), "{home}");
    // Ada's account never took Bob's sign-in: she still signs in alone.
    let mut ada = server.browser();
    ada.sign_in("github", "1", "ada").await;
    let home = ada.get("/").await.body;
    assert!(home.contains("Signed in as <b>@ada</b>"), "{home}");
    assert!(!home.contains("github, linear"), "{home}");
    // And signing in again as the one signed in changes nothing.
    ada.sign_in("github", "1", "ada").await;
    assert!(ada.get("/").await.body.contains("Signed in as <b>@ada</b>"));
}

#[tokio::test]
async fn a_member_joins_by_invite_and_a_removed_member_is_signed_out() {
    let server = Server::start().await;
    let mut ada = server.browser();
    ada.sign_in("github", "1", "ada").await;
    let team = ada.create_team("Ships").await;
    let join = ada.invite(&team).await;

    // Bob follows the link before signing in, signs in, and joins.
    let mut bob = server.browser();
    let first = bob.get(&join).await;
    assert!(first.body.contains("Join Ships"), "{}", first.body);
    bob.sign_in("github", "2", "bob").await;
    assert_eq!(
        bob.post(&join, &[]).await.location.unwrap(),
        format!("/teams/{team}")
    );
    assert_eq!(
        bob.post(&join, &[]).await.status,
        404,
        "an invite works once"
    );
    let token = bob.approve_device(&team, "bob-laptop").await;
    let accounts = &server.running.app.accounts;
    assert!(accounts.device_by_token(&token).unwrap().is_some());

    // Ada removes Bob: his device is signed out with him.
    let bob_id = accounts.members(&team).unwrap()[1].user.id.clone();
    ada.post(&format!("/teams/{team}/remove"), &[("user", &bob_id)])
        .await;
    assert!(accounts.device_by_token(&token).unwrap().is_none());
    assert_eq!(bob.get(&format!("/teams/{team}")).await.status, 404);
}

#[tokio::test]
async fn a_cross_site_form_is_refused() {
    let server = Server::start().await;
    let res = reqwest::Client::new()
        .post(server.url("/teams"))
        .header("origin", "https://evil.example")
        .form(&[("name", "x")])
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
}
