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

fn count(db: &Accounts, sql: &str) -> i64 {
    db.tx(|conn| Ok(conn.query_row(sql, [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn a_member_leaves_on_their_own_and_the_only_admin_cannot() {
    let db = db();
    let (team, bob, token, device) = team_with_device(&db);
    let ada = db.members(&team.id).unwrap()[0].user.clone();
    let refused = db.leave_team(&team.id, &ada.id).unwrap_err();
    assert!(
        refused.message.contains("only admin") && refused.message.contains("delete the team"),
        "{}",
        refused.message
    );
    assert_eq!(db.leave_team(&team.id, &bob.id).unwrap(), [device.row]);
    assert_eq!(db.device_by_token(&token).unwrap(), None);
    assert!(db.leave_team(&team.id, &bob.id).is_err(), "not in it now");

    // Once someone else manages the team, its founder may leave too.
    let carol = db.sign_in(&github("3", "carol")).unwrap();
    let invite = db.create_invite(&team.id, &ada.id, Role::Member).unwrap();
    db.accept_invite(&invite, &carol.id).unwrap();
    assert!(
        db.make_admin(&team.id, &ada.id, &carol.id).is_err(),
        "not hers to give"
    );
    db.make_admin(&team.id, &carol.id, &ada.id).unwrap();
    db.leave_team(&team.id, &ada.id).unwrap();
    assert_eq!(db.role(&team.id, &carol.id).unwrap(), Some(Role::Admin));
}

#[test]
fn deleting_an_account_removes_its_rows_and_frees_its_handle() {
    let db = db();
    let (team, bob, token, device) = team_with_device(&db);
    db.link(&bob.id, &linear("uuid-b", "bob")).unwrap();
    db.start_web_session(&bob.id).unwrap();
    db.start_device_code("waiting").unwrap();
    let waiting = db.start_device_code("bob-phone").unwrap();
    db.approve_code(&waiting.user_code, &bob.id, &team.id)
        .unwrap();

    // The founder is the team's only admin: refused, naming the team.
    let ada = db.members(&team.id).unwrap()[0].user.clone();
    let refused = db.delete_account(&ada.id).unwrap_err();
    assert!(refused.message.contains("Ships"), "{}", refused.message);
    assert!(db.user(&ada.id).unwrap().is_some());

    let left = db.delete_account(&bob.id).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, team.id);
    assert_eq!(db.device_by_token(&token).unwrap(), None);
    assert_eq!(db.user(&bob.id).unwrap(), None);
    // Its row number stays taken, signed out, so no new device inherits the
    // keys a team home recorded under it.
    let kept = db
        .device_by_row(device.row)
        .unwrap()
        .expect("the row is kept");
    assert_eq!((kept.user.as_str(), kept.client.as_str()), ("deleted", ""));
    assert!(!db.device_live(device.row).unwrap(), "signed out");
    for table in [
        "devices",
        "web_sessions",
        "identities",
        "members",
        "device_codes",
    ] {
        let sql = format!("SELECT count(*) FROM {table} WHERE user_id = '{}'", bob.id);
        assert_eq!(count(&db, &sql), 0, "{table}");
    }
    assert_eq!(
        count(&db, "SELECT count(*) FROM device_codes"),
        1,
        "a code nobody approved yet stays"
    );
    let used = format!("SELECT count(*) FROM invites WHERE used_by = '{}'", bob.id);
    assert_eq!(count(&db, &used), 0);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM invites WHERE used_by = 'deleted'"
        ),
        1,
        "the invite stays used"
    );

    // The same GitHub account now signs up afresh and gets the handle back.
    let again = db.sign_in(&github("2", "bob")).unwrap();
    assert_ne!(again.id, bob.id);
    assert_eq!(again.login, "bob");
    assert_eq!(db.teams_of(&again.id).unwrap(), []);
}

#[test]
fn account_data_is_the_persons_own_and_holds_no_secret() {
    let db = db();
    let (team, bob, token, device) = team_with_device(&db);
    let cookie = db.start_web_session(&bob.id).unwrap();
    let data = db.account_data(&bob.id).unwrap();
    assert_eq!(data["account"]["handle"], "bob");
    assert_eq!(data["signInMethods"][0]["providerId"], "2");
    assert_eq!(data["browserSessions"], 1);
    assert_eq!(data["teams"][0]["id"], team.id.as_str());
    assert_eq!(data["teams"][0]["role"], "member");
    assert_eq!(data["devices"][0]["id"], device.id.as_str());
    let text = data.to_string();
    for secret in [&token, &cookie, &hash_of(&token), &hash_of(&cookie)] {
        assert!(!text.contains(secret.as_str()));
    }
    assert!(!text.contains("\"ada\""), "nobody else: {text}");
}

#[test]
fn the_sweep_deletes_only_expired_sessions_and_codes() {
    let clock = Clock::at(0);
    let db = Accounts::in_memory(clock.clone()).unwrap();
    let ada = db.sign_in(&github("1", "ada")).unwrap();
    db.start_web_session(&ada.id).unwrap();
    db.start_device_code("old").unwrap();
    let team = db.create_team("Ships", &ada.id).unwrap();
    db.create_invite(&team.id, &ada.id, Role::Member).unwrap();
    clock.advance(20 * 60_000);
    db.start_device_code("new").unwrap();
    assert_eq!(db.sweep_expired().unwrap(), 1, "the old code");
    clock.advance(31 * 86_400_000);
    let fresh = db.start_web_session(&ada.id).unwrap();
    assert_eq!(
        db.sweep_expired().unwrap(),
        2,
        "the old session, the new code"
    );
    assert!(db.web_session_user(&fresh).unwrap().is_some());
    assert_eq!(
        count(&db, "SELECT count(*) FROM invites"),
        1,
        "nothing else"
    );
    assert_eq!(count(&db, "SELECT count(*) FROM users"), 1);
}
