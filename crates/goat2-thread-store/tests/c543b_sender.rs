//! C5-43b: an input's sender note (createdBy, senderThreadId, creationSource) is copied from
//! input.accepted into the queued entry and travels with it: resend holds, a return to the queue,
//! a pending steer, checkpoints, card.json, restart and replay. Inputs without it stay without.

mod common;

use common::*;
use goat2_thread_store::contract::*;

fn sent(id: &str) -> LogEvent {
    let LogEvent::InputAccepted(mut a) = input(id, "from the parent") else {
        unreachable!()
    };
    a.created_by = Some(Actor::Agent);
    a.sender_thread_id = Some(tid("parent"));
    a.creation_source = Some(CreationSource::Mcp);
    LogEvent::InputAccepted(a)
}

fn steering(input: &str, run: &str) -> LogEvent {
    LogEvent::InputSteering(InputSteering {
        input_id: InputId::new(input),
        run_id: RunId::new(run),
    })
}

fn has_note(q: &QueuedInput) -> bool {
    q.created_by == Some(Actor::Agent)
        && q.sender_thread_id == Some(tid("parent"))
        && q.creation_source == Some(CreationSource::Mcp)
}

fn find<'a>(fold: &'a Fold, id: &str) -> &'a QueuedInput {
    fold.queued_inputs
        .iter()
        .chain(fold.pending_steers.iter())
        .chain(fold.held_inputs.iter().flat_map(|h| h.inputs.iter()))
        .find(|q| q.input_id.as_str() == id)
        .unwrap_or_else(|| panic!("{id} not in the fold"))
}

#[test]
fn the_sender_note_travels_with_the_queued_input() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let fold = |store: &goat2_thread_store::Store| store.fold(&t).unwrap().unwrap();
    // Queued, then held behind resend:r1 (the run never reached the engine).
    store
        .append(&t, vec![sent("i1"), input("plain", "x")])
        .unwrap();
    assert!(has_note(&fold(&store).queued_inputs[0]));
    let plain = find(&fold(&store), "plain").clone();
    assert!(
        plain.created_by.is_none()
            && plain.sender_thread_id.is_none()
            && plain.creation_source.is_none()
    );
    store
        .append(
            &t,
            vec![
                started("r1", &["i1"]),
                finished("r1", RunOutcome::KnownUnknown),
            ],
        )
        .unwrap();
    let f = fold(&store);
    assert_eq!(f.held_inputs.len(), 1);
    assert!(has_note(&f.held_inputs[0].inputs[0]));
    // Back at the front of the queue on resend.
    store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Resend)])
        .unwrap();
    let f = fold(&store);
    assert_eq!(f.queued_inputs[0].input_id.as_str(), "i1");
    assert!(has_note(&f.queued_inputs[0]));
    // A steer in its send window, then held when its run ends.
    store
        .append(
            &t,
            vec![
                sent("i2"),
                started("r2", &["i1"]),
                accepted("r2"),
                steering("i2", "r2"),
            ],
        )
        .unwrap();
    let f = fold(&store);
    assert_eq!(f.pending_steers[0].input_id.as_str(), "i2");
    assert!(has_note(&f.pending_steers[0]));
    store
        .append(&t, vec![finished("r2", RunOutcome::Completed)])
        .unwrap();
    assert!(has_note(find(&fold(&store), "i2")));
    // The checkpoint written after run.finished carries it, and card.json too.
    let log = log_text(dir.path(), "t");
    let checkpoint: serde_json::Value = log
        .lines()
        .rev()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|l| l["type"] == "checkpoint")
        .expect("a checkpoint line");
    let held = &checkpoint["fold"]["heldInputs"][0]["inputs"][0];
    assert_eq!(held["inputId"], "i2");
    assert_eq!(held["createdBy"], "agent");
    assert_eq!(held["senderThreadId"], "parent");
    assert_eq!(held["creationSource"], "mcp");
    let card: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/t/card.json")).unwrap())
            .unwrap();
    let plain_json = card["fold"]["queuedInputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["inputId"] == "plain")
        .unwrap()
        .clone();
    assert!(plain_json.get("createdBy").is_none() && plain_json.get("creationSource").is_none());
    // Restart and replay agree.
    let before = fold(&store);
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(fold(&store), before);
    let (_, replayed) = replay(dir.path(), "t");
    assert_eq!(replayed, before);
}
