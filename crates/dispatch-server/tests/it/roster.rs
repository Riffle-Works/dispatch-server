//! `team.roster` with `have`: a core that already holds the device list is
//! told so in a few bytes, and only while its list is the current one.

use keys::roster::{self, Body, Roster, Stored};
use serde_json::{Value, json};

use crate::core::{Member, connect};
use crate::link::{Hosted, host};
use crate::support::Server;

fn entries(answer: &Value) -> Vec<Stored> {
    serde_json::from_value(answer["entries"].clone()).unwrap()
}

impl Hosted {
    async fn roster(&mut self, have: Option<&str>) -> Value {
        let mut params = json!({ "team": self.team });
        if let Some(have) = have {
            params["have"] = have.into();
        }
        self.link.call("team.roster", params).await.unwrap()
    }

    /// The list the whole answer gives, checked as a core checks it.
    async fn list(&mut self) -> Roster {
        roster::verify(&entries(&self.roster(None).await)).unwrap()
    }

    async fn append(&mut self, body: Body) {
        let head = self.list().await.head;
        let entry = roster::sign(&head, body, &self.member.keys).unwrap();
        self.link
            .call("team.append", json!({ "team": self.team, "entry": entry }))
            .await
            .unwrap();
    }
}

fn admit(device: &Member) -> Body {
    Body::Admit {
        device: device.keys.public("second"),
        credential: None,
    }
}

#[tokio::test]
async fn an_unchanged_list_is_answered_by_its_head_and_a_changed_one_whole() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let second = Member::new();
    a.append(admit(&second)).await;
    let held = a.list().await;

    let same = a.roster(Some(&held.head)).await;
    assert_eq!(same, json!({ "value": held.head }), "no entries at all");

    // The very next ask after a removal gives the list without the device.
    a.append(Body::Remove {
        device: second.id(),
    })
    .await;
    let changed = a.roster(Some(&held.head)).await;
    let now = roster::verify(&entries(&changed)).unwrap();
    assert!(now.device(&second.id()).is_none(), "{changed}");
    assert_eq!(now.epoch, 1);
    assert_eq!(changed, a.roster(None).await, "whole, as without `have`");
    assert_eq!(
        a.roster(Some(&now.head)).await,
        json!({ "value": now.head })
    );
}

#[tokio::test]
async fn a_core_that_does_not_say_what_it_has_gets_the_whole_list_every_time() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let first = a.roster(None).await;
    assert_eq!(entries(&first).len(), 1);
    assert_eq!(first.as_object().unwrap().len(), 1, "only entries: {first}");
    assert_eq!(a.roster(None).await, first);
    // A head this list never had, or none, is not the current one.
    for have in ["", "nonsense"] {
        assert_eq!(a.roster(Some(have)).await, first, "{have:?}");
    }
}

#[tokio::test]
async fn another_teams_head_tells_a_device_nothing() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let boats = server.team("bob", "Boats").await;
    let mut a = host(&server, &ships).await;
    let head = a.list().await.head;
    let mut b = connect(&server.running.url(), &boats.token).await.unwrap();
    for have in [head.as_str(), "nonsense"] {
        let err = b
            .call("team.roster", json!({ "team": a.team, "have": have }))
            .await
            .unwrap_err();
        assert_eq!(err["data"]["kind"], "not_found", "{err}");
    }
}
