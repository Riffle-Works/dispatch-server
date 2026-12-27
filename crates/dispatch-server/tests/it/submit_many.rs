//! `sealed.submitMany`: a core that was offline sends its queue in a few
//! calls. Each change passes every check `sealed.submit` makes, and costs
//! what it costs there.

use dispatch_server::clock::Clock;
use serde_json::{Value, json};

use crate::core::{Member, connect};
use crate::link::{Hosted, host};
use crate::support::Server;

const MANY: &str = "sealed.submitMany";

fn kind(err: &Value) -> &str {
    err["data"]["kind"].as_str().unwrap_or_default()
}

/// The founder's change `cid`, as `sealed.submit` takes it.
fn change(a: &Hosted, cid: &str) -> Value {
    let sealed = a.member.seal(&a.key, &a.team, &a.project, cid, b"x");
    json!({ "project": a.project, "sealed": sealed })
}

fn changes(a: &Hosted, name: &str, count: usize) -> Value {
    let all: Vec<Value> = (0..count)
        .map(|i| change(a, &format!("{name}{i}")))
        .collect();
    json!({ "changes": all })
}

/// The changes the project's log holds, in order.
async fn stored(a: &mut Hosted) -> Vec<Value> {
    let hello = json!({ "project": a.project, "after": 0 });
    let log = a.link.call("sealed.hello", hello).await.unwrap();
    let entries = log["entries"].as_array().unwrap();
    entries.iter().map(|e| e["command"].clone()).collect()
}

#[tokio::test]
async fn a_run_is_lined_up_in_order_answered_one_by_one_and_announced_once() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let token = ships.admin.approve_device(&ships.id, "desk").await;
    let mut b = connect(&server.running.url(), &token).await.unwrap();
    b.call("core.status", json!({})).await.unwrap();

    let run = changes(&a, "c", 5);
    let answer = a.link.call(MANY, run.clone()).await.unwrap();
    let numbered: Vec<Value> = (1..=5).map(|n| json!({ "n": n })).collect();
    assert_eq!(answer, json!({ "results": numbered }), "no error member");
    let sent: Vec<Value> = run["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["sealed"].clone())
        .collect();
    assert_eq!(stored(&mut a).await, sent);

    b.call("core.status", json!({})).await.unwrap();
    let lined: Vec<&Value> = b
        .notices
        .iter()
        .filter(|n| n["method"] == "sealed.lined")
        .map(|n| &n["params"])
        .collect();
    assert_eq!(lined, [&json!({ "project": a.project, "n": 5 })]);

    // Sent again after a lost answer, nothing is lined up twice.
    let again = a.link.call(MANY, run).await.unwrap();
    assert_eq!(again["results"].as_array().unwrap().len(), 5, "{again}");
    assert_eq!(stored(&mut a).await.len(), 5);
}

#[tokio::test]
async fn a_run_stops_at_the_first_change_sealed_submit_would_refuse() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let boats = server.team("bob", "Boats").await;
    let mut a = host(&server, &ships).await;
    let mut b = host(&server, &boats).await;

    let own = |by: &Member, cid: &str| {
        let sealed = by.seal(&a.key, &a.team, &a.project, cid, b"x");
        json!({ "project": a.project, "sealed": sealed })
    };
    let mut forged = own(&Member::new(), "forged");
    forged["sealed"]["header"]["device"] = json!(a.member.id());
    let mut tampered = change(&a, "tampered");
    tampered["sealed"]["header"]["outer"] = json!("another");
    let mut elsewhere = change(&a, "elsewhere");
    elsewhere["project"] = json!(b.project);
    let refused = [
        ("another team's project", change(&b, "theirs")),
        ("a change sealed for another project", elsewhere),
        ("a device not on the list", own(&Member::new(), "stranger")),
        ("a forged sender", forged),
        ("a changed header", tampered),
        (
            "a path for a project",
            json!({ "project": "../x", "sealed": {} }),
        ),
        ("no sealed value", json!({ "project": a.project })),
    ];
    for (i, (what, bad)) in refused.into_iter().enumerate() {
        let before = stored(&mut a).await.len();
        let alone = a.link.call("sealed.submit", bad.clone()).await.unwrap_err();
        let run = json!({ "changes": [
            change(&a, &format!("first{i}")), bad, change(&a, &format!("after{i}")),
        ] });
        let answer = a.link.call(MANY, run).await.unwrap();
        assert_eq!(answer["results"], json!([{ "n": before + 1 }]), "{what}");
        assert_eq!(kind(&answer["error"]), kind(&alone), "{what}: {answer}");
        assert_eq!(stored(&mut a).await.len(), before + 1, "{what}");
    }
    assert_eq!(stored(&mut b).await, Vec::<Value>::new(), "Boats");
}

#[tokio::test]
async fn a_malformed_run_is_refused_whole() {
    let server = Server::start().await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let one = change(&a, "c");
    for params in [
        json!({}),
        json!({ "changes": one }),
        json!({ "changes": "x" }),
        json!({ "changes": null }),
        json!({ "changes": [one], "team": a.team }),
        json!(null),
    ] {
        let err = a.link.call(MANY, params.clone()).await.unwrap_err();
        assert_eq!(kind(&err), "invalid_params", "{params}: {err}");
    }
    // By position the changes would not be counted against the limit.
    let err = a.link.call(MANY, json!([[one]])).await.unwrap_err();
    assert_eq!(kind(&err), "invalid_request", "{err}");
    // A run whose first entry is no change takes nothing.
    let none = json!({ "changes": [7, one] });
    let answer = a.link.call(MANY, none).await.unwrap();
    assert_eq!(answer["results"], json!([]));
    assert_eq!(kind(&answer["error"]), "invalid_params", "{answer}");
    assert_eq!(stored(&mut a).await, Vec::<Value>::new());
}

#[tokio::test]
async fn a_run_costs_the_message_limit_one_message_per_change() {
    // The clock stands still, so nothing is refilled until it is moved.
    let clock = Clock::at(1_800_000_000_000);
    let limit = |c: &mut dispatch_server::Config| (c.rate_per_s, c.rate_burst) = (10, 20);
    let server = Server::start_full(limit, clock.clone()).await;
    let ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    clock.advance(2_000);

    // A flood of full calls stores one burst and no more.
    let flood = changes(&a, "a", 20);
    a.link.call(MANY, flood).await.unwrap();
    for i in 0..30 {
        let more = changes(&a, &format!("flood{i}-"), 20);
        let err = a.link.call(MANY, more).await.unwrap_err();
        assert_eq!(kind(&err), "unavailable", "{err}");
    }
    // Nor is there room for one single change beside it.
    let single = change(&a, "single");
    let err = a.link.call("sealed.submit", single).await.unwrap_err();
    assert_eq!(kind(&err), "unavailable", "{err}");

    // A refused call spent nothing: a full one fits once the burst is back,
    // and not before.
    let next = changes(&a, "b", 20);
    clock.advance(1_900);
    a.link.call(MANY, next.clone()).await.unwrap_err();
    clock.advance(100);
    a.link.call(MANY, next).await.unwrap();

    // More changes than a burst can never be paid for: refused for good,
    // at the price of the whole burst.
    clock.advance(2_000);
    let err = a.link.call(MANY, changes(&a, "big", 21)).await.unwrap_err();
    assert_eq!(kind(&err), "invalid_params", "{err}");
    let err = a.link.call("core.status", json!({})).await.unwrap_err();
    assert_eq!(kind(&err), "unavailable", "{err}");

    clock.advance(2_000);
    assert_eq!(stored(&mut a).await.len(), 40);
}

#[tokio::test]
async fn a_device_signed_out_cannot_send_a_run() {
    let server = Server::start().await;
    let mut ships = server.team("ada", "Ships").await;
    let mut a = host(&server, &ships).await;
    let run = changes(&a, "c", 2);
    let device = server.running.app.accounts.devices_of(&ships.id).unwrap()[0]
        .id
        .clone();
    let form = [("device", device.as_str())];
    let revoke = format!("/teams/{}/devices/revoke", ships.id);
    ships.admin.post(&revoke, &form).await;
    a.link.call(MANY, run).await.unwrap_err();
    let token = ships.admin.approve_device(&ships.id, "desk").await;
    a.link = connect(&server.running.url(), &token).await.unwrap();
    assert_eq!(stored(&mut a).await, Vec::<Value>::new());
}
