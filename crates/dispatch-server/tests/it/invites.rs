//! Step 9: the server holds an invite's sealed key and hands it over once,
//! never seeing the secret that opens it.

use keys::invite::{InvitePayload, InviteSecret, SealedInvite};
use keys::roster::Credential;
use serde_json::json;

use crate::core::connect;
use crate::link::host;
use crate::support::Server;

#[tokio::test]
async fn an_invite_cannot_be_used_twice_and_the_server_never_sees_its_secret() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let secret = InviteSecret::generate();
    let expires_ms = kernel::now_ms() + 3_600_000;
    let payload = InvitePayload {
        team: a.team.clone(),
        keys: vec![keys::b64(a.key.bytes())],
        credential: Credential::new(&a.team, &secret.id(), expires_ms, &a.member.keys),
    };
    let sealed = secret.seal(&payload).unwrap();
    a.link
        .call(
            "team.putInvite",
            json!({ "team": a.team, "id": secret.id(), "sealed": sealed, "expiresMs": expires_ms }),
        )
        .await
        .unwrap();
    let link = secret.link(&a.team, &server.running.app.server_id);
    let in_link = link.rsplit('#').next().unwrap().to_owned();
    let key_text = keys::b64(a.key.bytes());

    let bytes = server.all_bytes();
    assert!(
        bytes.contains(&secret.id()),
        "the invite is filed by its id"
    );
    assert!(
        !bytes.contains(&in_link),
        "but the link's secret is nowhere"
    );
    assert!(!bytes.contains(&key_text), "nor the team key it carries");

    // Another device of the team takes it once.
    let joiner_token = ships.admin.approve_device(&ships.id, "new").await;
    let mut joiner = connect(&server.running.url(), &joiner_token).await.unwrap();
    let taken = joiner
        .call("team.takeInvite", json!({ "id": secret.id() }))
        .await
        .unwrap();
    let opened: SealedInvite = serde_json::from_value(taken["value"].clone()).unwrap();
    let (_, _, parsed) = InviteSecret::parse(&link).unwrap();
    assert_eq!(parsed.open(&opened).unwrap().keys, payload.keys);
    let again = joiner
        .call("team.takeInvite", json!({ "id": secret.id() }))
        .await
        .unwrap_err();
    assert_eq!(again["data"]["kind"], "not_found");
}
