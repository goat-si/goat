//! What a hub's Inbox sends for the open requests of other machines ([remote_inbox_items]).

use goat2_contracts::{DecisionItem, Epoch, MachineRef, ThreadCard, ThreadId};
use goat2_mesh::remote::RemoteCards;
use serde_json::{Value, json};

use super::remote_inbox_items;

/// The inbox item a hub builds for one reachable owner whose card carries `needs_you`.
fn item_of(needs_you: Value, change: impl FnOnce(&mut ThreadCard)) -> Option<DecisionItem> {
    let mut card: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card["id"] = json!("thr-1");
    card["title"] = json!("Release train");
    card["needsYou"] = needs_you;
    card["cardSeq"] = json!(1);
    let mut card: ThreadCard = serde_json::from_value(card).unwrap();
    change(&mut card);
    let hub = RemoteCards::new(std::num::NonZeroUsize::new(10).unwrap());
    let mut feed = hub
        .attach(MachineRef {
            node_id: "node-owner".into(),
            name: "Owner".into(),
        })
        .unwrap();
    feed.apply(|p| {
        let mut out = p.changed(card);
        out.extend(p.caught_up(Epoch::new("ep"), 1));
        (out, ())
    });
    let mut items = remote_inbox_items(&hub);
    assert!(items.len() <= 1);
    items.pop()
}

fn wire(needs_you: Value) -> Value {
    serde_json::to_value(item_of(needs_you, |_| ()).expect("one item")).unwrap()
}

/// The placeholder a hub sends when nothing can be answered from it: no request to address.
fn assert_placeholder(item: &Value, id: &str) {
    assert_eq!(item["id"], id, "{item}");
    assert!(item.get("dock").is_none_or(Value::is_null), "{item}");
    assert!(item.get("pending").is_none_or(Value::is_null), "{item}");
    assert_eq!(item["truncated"], true, "{item}");
}

#[test]
fn a_resend_with_an_id_is_complete_and_answerable() {
    let item = wire(
        json!({"kind":"resend","summary":"The engine could not start.","requestId":"resend:r1"}),
    );
    assert_eq!(item["id"], "pending:thr-1:resend:r1", "the owner's own id");
    assert_eq!(item["machine"]["nodeId"], "node-owner");
    assert_eq!(
        item["dock"],
        json!({"threadId":"thr-1","requestId":"resend:r1"})
    );
    assert_eq!(item["pending"]["threadId"], "thr-1");
    assert_eq!(item["pending"]["requestId"], "resend:r1");
    assert_ne!(item["truncated"], true, "{item}");
    assert_eq!(item["source"], "pending_request");
}

/// Its answers are fixed (Resend, Drop), so a long title that had to be cut hides none of them.
#[test]
fn a_resend_stays_answerable_when_its_thread_title_is_cut() {
    let item = item_of(
        json!({"kind":"resend","summary":"The engine could not start.","requestId":"resend:r1"}),
        |card| card.title = "x".repeat(400),
    )
    .unwrap();
    assert!(item.from.thread_title.unwrap().chars().count() < 400);
    assert!(!item.truncated);
}

/// Informed approval: the summary never holds the command, the choices or the warnings, so these
/// name their request and stay truncated with nothing to answer from. Their id is never the owner's:
/// a phone paired to both machines would replace the owner's complete item with this summary.
#[test]
fn a_question_an_approval_and_a_decision_name_their_request_but_stay_a_summary() {
    for (kind, id) in [
        ("question", "pending:thr-1:remote-node-owner-question"),
        ("approval", "pending:thr-1:remote-node-owner-approval"),
        ("decision", "decision:thr-1:remote-node-owner-decision"),
    ] {
        let item = wire(json!({"kind":kind,"summary":"Run the migration","requestId":"req-1"}));
        assert_eq!(item["id"], id, "{kind}");
        assert_eq!(
            item["dock"],
            json!({"threadId":"thr-1","requestId":"req-1"}),
            "{kind}"
        );
        assert!(item.get("pending").is_none_or(Value::is_null), "{item}");
        assert_eq!(item["truncated"], true, "{kind}");
        assert!(
            item.get("options")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty),
            "{item}"
        );
    }
}

/// A filled dock would let phone builds already installed enable these without their details.
#[test]
fn other_kinds_keep_the_placeholder_even_with_an_id() {
    for kind in ["signin", "secret", "handoff", "usage_limit", "future_kind"] {
        let item = wire(json!({"kind":kind,"summary":"Do it","requestId":"req-1"}));
        assert_placeholder(&item, &format!("pending:thr-1:remote-node-owner-{kind}"));
        assert!(!item.to_string().contains("req-1"), "{item}");
    }
}

#[test]
fn a_card_without_a_usable_id_keeps_the_placeholder() {
    let long = "r".repeat(goat2_contracts::limits::DECISION_ID_MAX_CHARS);
    let escalation = format!("escalation_{}", "a".repeat(64));
    for request_id in [
        // An owner older than `needsYou.requestId`.
        None,
        Some(String::new()),
        // The item id made from it would pass its wire bound.
        Some(long),
        // Owner decision 2026-12-23: answered only on the machine that asks, also when an owner
        // names one by mistake.
        Some(escalation),
    ] {
        for kind in ["resend", "question", "approval", "decision"] {
            let mut needs = json!({"kind":kind,"summary":"Do it"});
            if let Some(id) = &request_id {
                needs["requestId"] = json!(id);
            }
            let prefix = if kind == "decision" {
                "decision"
            } else {
                "pending"
            };
            assert_placeholder(
                &wire(needs),
                &format!("{prefix}:thr-1:remote-node-owner-{kind}"),
            );
        }
    }
}

#[test]
fn a_fenced_thread_has_no_item() {
    let item = item_of(
        json!({"kind":"resend","summary":"Choose","requestId":"resend:r1"}),
        |card| {
            card.id = ThreadId::new("thr-fenced");
            card.fenced = Some(goat2_contracts::ThreadFence {
                at: goat2_contracts::IsoDateTime("2026-12-23T10:00:00Z".into()),
                reason: goat2_contracts::FenceReason::LogWriteFailed,
            });
        },
    );
    assert!(item.is_none());
}
