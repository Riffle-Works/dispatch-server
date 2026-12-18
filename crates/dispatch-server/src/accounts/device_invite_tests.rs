//! A core invite admits one person, only through a code still waiting, and
//! only when an admin of its team filed it.

use super::*;

const NOW: i64 = 1_000_000;
const HOUR: i64 = 3_600_000;

fn db() -> Accounts {
    Accounts::in_memory(Clock::at(NOW)).unwrap()
}

fn person(db: &Accounts, login: &str) -> String {
    db.sign_in(&Identity {
        provider: "github".into(),
        subject: login.into(),
        login: login.into(),
        name: None,
    })
    .unwrap()
    .id
}

/// Ships, its admin ada, and an invite `inv-1` ada filed there.
fn ships(db: &Accounts) -> (String, String) {
    let ada = person(db, "ada");
    let team = db.create_team("Ships", &ada).unwrap().id;
    db.file_core_invite("inv-1", &team, &ada, NOW + HOUR)
        .unwrap();
    (team, ada)
}

fn code(db: &Accounts, invite: &str) -> DeviceCode {
    db.start_device_code_for("laptop", Some(invite)).unwrap()
}

fn member(db: &Accounts, team: &str, user: &str) -> bool {
    db.role(team, user).unwrap().is_some()
}

#[test]
fn an_invite_admits_one_person_only() {
    let db = db();
    let (team, _) = ships(&db);
    let (bob, carl) = (person(&db, "bob"), person(&db, "carl"));
    let first = code(&db, "inv-1");
    let second = code(&db, "inv-1");
    assert_eq!(
        db.approve_invited_code(&first.user_code, &bob).unwrap().id,
        team
    );
    let again = db
        .approve_invited_code(&second.user_code, &carl)
        .unwrap_err();
    assert!(again.message.contains("already used"), "{}", again.message);
    assert!(member(&db, &team, &bob));
    assert!(
        !member(&db, &team, &carl),
        "the second person is not let in"
    );
    assert!(matches!(
        db.claim_code(&second.device_code).unwrap(),
        Claim::Pending
    ));
}

#[test]
fn a_denied_expired_or_already_approved_code_grants_nothing() {
    let db = db();
    let (team, _) = ships(&db);
    let (bob, carl, dan) = (person(&db, "bob"), person(&db, "carl"), person(&db, "dan"));

    let denied = code(&db, "inv-1");
    db.deny_code(&denied.user_code).unwrap();
    assert!(db.approve_invited_code(&denied.user_code, &bob).is_err());

    // Approved for carl by... carl is not in Ships: a code someone else
    // already approved cannot be approved again into the team.
    let taken = code(&db, "inv-1");
    let other = db.create_team("Boats", &dan).unwrap().id;
    db.approve_code(&taken.user_code, &dan, &other).unwrap();
    assert!(db.approve_invited_code(&taken.user_code, &carl).is_err());

    let late = code(&db, "inv-1");
    db.clock.advance(20 * 60_000); // past a code's life, not the invite's
    assert!(db.approve_invited_code(&late.user_code, &carl).is_err());

    for who in [&bob, &carl] {
        assert!(!member(&db, &team, who), "nobody got in");
    }
    // The invite is still there for a code that is waiting.
    let fresh = code(&db, "inv-1");
    assert_eq!(
        db.approve_invited_code(&fresh.user_code, &bob).unwrap().id,
        team
    );
}

#[test]
fn only_an_admins_invite_is_filed_and_never_moved_or_kept_long() {
    let db = db();
    let (team, ada) = ships(&db);
    let bob = person(&db, "bob");
    db.tx(|conn| {
        conn.execute(
            "INSERT INTO members (team_id, user_id, role, joined_ms) VALUES (?1, ?2, 'member', 0)",
            (&team, &bob),
        )?;
        Ok(())
    })
    .unwrap();

    // A member's device files nothing: the website lets only admins invite.
    db.file_core_invite("inv-bob", &team, &bob, NOW + HOUR)
        .unwrap();
    assert_eq!(
        db.code_invite(&code(&db, "inv-bob").user_code).unwrap(),
        CodeInvite::Gone
    );

    // Another team's admin cannot take over an id filed for Ships.
    let dan = person(&db, "dan");
    let boats = db.create_team("Boats", &dan).unwrap().id;
    db.file_core_invite("inv-1", &boats, &dan, NOW + HOUR)
        .unwrap();
    match db.code_invite(&code(&db, "inv-1").user_code).unwrap() {
        CodeInvite::Team(t) => assert_eq!(t.id, team),
        other => panic!("{other:?}"),
    }

    // Asking for a year keeps it a week at most.
    db.file_core_invite("inv-long", &team, &ada, NOW + 365 * 24 * HOUR)
        .unwrap();
    db.clock.advance(7 * 24 * HOUR + 1);
    assert_eq!(
        db.code_invite(&code(&db, "inv-long").user_code).unwrap(),
        CodeInvite::Gone
    );
}

#[test]
fn taking_an_invite_forgets_it_only_for_its_own_team() {
    let db = db();
    let (team, _) = ships(&db);
    let dan = person(&db, "dan");
    let boats = db.create_team("Boats", &dan).unwrap().id;
    db.forget_core_invite("inv-1", &boats).unwrap();
    assert!(matches!(
        db.code_invite(&code(&db, "inv-1").user_code).unwrap(),
        CodeInvite::Team(_)
    ));
    db.forget_core_invite("inv-1", &team).unwrap();
    assert_eq!(
        db.code_invite(&code(&db, "inv-1").user_code).unwrap(),
        CodeInvite::Gone
    );
}
