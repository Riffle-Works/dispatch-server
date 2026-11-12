//! Steps 2–4 at the account database: one account however you sign in, a
//! removed member's devices refused, and device sign-in with a code.

use super::*;

fn github(subject: &str, login: &str) -> Identity {
    Identity {
        provider: "github".into(),
        subject: subject.into(),
        login: login.into(),
        name: None,
    }
}

fn linear(subject: &str, login: &str) -> Identity {
    Identity {
        provider: "linear".into(),
        subject: subject.into(),
        login: login.into(),
        name: Some("Ada L".into()),
    }
}

fn db() -> Accounts {
    Accounts::in_memory(Clock::at(1_000_000)).unwrap()
}

#[test]
fn signing_in_two_ways_lands_on_one_account() {
    let db = db();
    let ada = db.sign_in(&github("17", "Ada")).unwrap();
    assert_eq!(ada.login, "ada");
    db.link(&ada.id, &linear("uuid-1", "ada.l")).unwrap();
    assert_eq!(
        db.sign_in(&linear("uuid-1", "whatever")).unwrap().id,
        ada.id
    );
    assert_eq!(db.sign_in(&github("17", "Ada")).unwrap().id, ada.id);
    assert_eq!(db.providers_of(&ada.id).unwrap(), ["github", "linear"]);

    // Another account cannot take an identity that is already held.
    let bob = db.sign_in(&github("18", "ada")).unwrap();
    assert_ne!(bob.login, "ada", "a handle is never handed on");
    let refused = db.link(&bob.id, &linear("uuid-1", "x")).unwrap_err();
    assert!(refused.message.contains("@ada"), "{}", refused.message);
}

#[test]
fn web_sessions_expire() {
    let clock = Clock::at(0);
    let db = Accounts::in_memory(clock.clone()).unwrap();
    let ada = db.sign_in(&github("1", "ada")).unwrap();
    let cookie = db.start_web_session(&ada.id).unwrap();
    assert_eq!(db.web_session_user(&cookie).unwrap(), Some(ada));
    clock.advance(31 * 86_400_000);
    assert_eq!(db.web_session_user(&cookie).unwrap(), None);
}

/// A member with an approved device, on a team `ada` founded.
fn team_with_device(db: &Accounts) -> (Team, User, String, Device) {
    let ada = db.sign_in(&github("1", "ada")).unwrap();
    let bob = db.sign_in(&github("2", "bob")).unwrap();
    let team = db.create_team("Ships", &ada.id).unwrap();
    let invite = db.create_invite(&team.id, &ada.id, Role::Member).unwrap();
    assert_eq!(db.accept_invite(&invite, &bob.id).unwrap().id, team.id);
    let code = db.start_device_code("bob-laptop").unwrap();
    assert_eq!(db.claim_code(&code.device_code).unwrap(), Claim::Pending);
    db.approve_code(&code.user_code.to_lowercase(), &bob.id, &team.id)
        .unwrap();
    let Claim::Ok { token, device } = db.claim_code(&code.device_code).unwrap() else {
        panic!("approved")
    };
    assert_eq!(
        db.claim_code(&code.device_code).unwrap(),
        Claim::Expired,
        "a token is collected once"
    );
    (team, bob, token, device)
}

#[test]
fn a_removed_members_devices_are_refused_from_then_on() {
    let db = db();
    let (team, bob, token, device) = team_with_device(&db);
    assert_eq!(db.device_by_token(&token).unwrap(), Some(device.clone()));
    assert_eq!(db.members(&team.id).unwrap().len(), 2);
    assert_eq!(db.remove_member(&team.id, &bob.id).unwrap(), [device.row]);
    assert_eq!(db.device_by_token(&token).unwrap(), None);
    assert!(!db.device_live(device.row).unwrap());
    assert_eq!(db.members(&team.id).unwrap().len(), 1);
}

#[test]
fn a_revoked_device_token_is_refused_and_codes_are_checked() {
    let db = db();
    let (team, bob, token, device) = team_with_device(&db);
    let carol = db.sign_in(&github("3", "carol")).unwrap();
    assert!(
        db.revoke_device(&team.id, &device.id, &carol.id).is_err(),
        "not hers"
    );
    db.revoke_device(&team.id, &device.id, &bob.id).unwrap();
    assert_eq!(db.device_by_token(&token).unwrap(), None);

    // Approving needs membership; a denied code never yields a token.
    let code = db.start_device_code("x").unwrap();
    assert!(
        db.approve_code(&code.user_code, &carol.id, &team.id)
            .is_err()
    );
    db.deny_code(&code.user_code).unwrap();
    assert_eq!(db.claim_code(&code.device_code).unwrap(), Claim::Denied);
}

#[test]
fn an_invite_works_once_and_the_last_admin_stays() {
    let db = db();
    let ada = db.sign_in(&github("1", "ada")).unwrap();
    let bob = db.sign_in(&github("2", "bob")).unwrap();
    let carol = db.sign_in(&github("3", "carol")).unwrap();
    let team = db.create_team("Ships", &ada.id).unwrap();
    let invite = db.create_invite(&team.id, &ada.id, Role::Member).unwrap();
    db.accept_invite(&invite, &bob.id).unwrap();
    assert!(db.accept_invite(&invite, &carol.id).is_err());
    assert!(db.remove_member(&team.id, &ada.id).is_err());
    assert_eq!(db.server_id().unwrap(), db.server_id().unwrap());
}
