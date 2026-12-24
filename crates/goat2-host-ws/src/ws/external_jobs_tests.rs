use std::num::NonZeroUsize;
use std::sync::Mutex;

use goat2_contracts::{Epoch, MachineRef, ThreadCard};
use goat2_mesh::remote::RemoteCards;
use serde_json::json;

use super::*;

#[test]
fn a_peers_job_fields_leave_every_relayed_thread_frame() {
    let fields =
        || json!({"id": "t", "externalJobId": "job_theirs", "originClient": {"key": "oc_x"}});
    let mut caught_up = json!({"type": "thread_caught_up", "card": fields()});
    strip_relayed(&mut caught_up);
    assert_eq!(caught_up["card"], json!({"id": "t"}));

    let changed = || {
        json!({"type": "thread.changed", "seq": 4, "externalJobId": "job_theirs",
            "originClient": {"key": "oc_x"}, "title": "T"})
    };
    let kept = json!({"type": "thread.changed", "seq": 4, "title": "T"});
    let mut one = json!({"type": "thread_event", "line": changed()});
    strip_relayed(&mut one);
    assert_eq!(one["line"], kept);

    // A tool's own output may use the same words: only the card fields go.
    let item = json!({"type": "item", "externalJobId": "text of a tool"});
    let mut batch = json!({"type": "thread_events", "lines": [
        changed(), item, {"type": "checkpoint", "card": fields()},
    ]});
    strip_relayed(&mut batch);
    assert_eq!(
        batch["lines"],
        json!([kept, item, {"type": "checkpoint", "card": {"id": "t"}}])
    );
}

#[test]
fn a_card_that_came_before_its_job_is_labeled_and_sent_again() {
    let machine: MachineRef = serde_json::from_value(json!({"nodeId": "m", "name": "M"})).unwrap();
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.id = ThreadId::from("t");
    card.card_seq = 1;
    card.external_job_id = Some(ExternalJobId::new("job_theirs"));
    let id = card.id.clone();
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let job: Arc<Mutex<Option<ExternalJobId>>> = Arc::default();
    let known = job.clone();
    assert!(hub.set_card_labels(Arc::new(move |node, card| {
        assert_eq!(node, "m");
        card.external_job_id = known.lock().unwrap().clone();
    })));
    let mut feed = hub.attach(machine).unwrap();
    feed.apply(|p| {
        let mut out = p.changed(card.clone());
        out.extend(p.caught_up(Epoch::new("remote-1"), 1));
        (out, ())
    });
    assert_eq!(hub.card("m", &id).unwrap().external_job_id, None);

    let mut events = hub.subscribe();
    let ours = ExternalJobId::new("job_ours");
    *job.lock().unwrap() = Some(ours.clone());
    hub.relabel("m", &id);
    assert_eq!(
        hub.card("m", &id).unwrap().external_job_id,
        Some(ours.clone())
    );
    let RemoteEvent::Changes { changes, .. } = events.try_recv().unwrap() else {
        panic!("a relabeled card is sent again");
    };
    let sent: Vec<_> = changes.iter().collect();
    assert!(
        matches!(sent[..], [CardChange::Changed(c)] if c.external_job_id == Some(ours.clone())),
        "{sent:?}"
    );
    hub.relabel("m", &id);
    assert!(
        events.try_recv().is_err(),
        "nothing changed, nothing is sent"
    );
}
