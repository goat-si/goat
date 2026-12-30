//! `CardIndexes` through the FFI object: the same answers as the core's indexes, shared across threads, and the
//! canonical child-list key.

use goat2_client_core::ChildCard;
use goat2_client_ffi::{CardIndexes, child_list_key};
use std::sync::Arc;

fn card(id: &str) -> ChildCard {
    ChildCard {
        id: id.to_owned(),
        node_id: None,
        parent_thread_id: None,
        launched_by: None,
        title: id.to_owned(),
        status: "idle".to_owned(),
        active_run_id: None,
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: String::new(),
        archived_at: None,
        fenced: false,
        needs_you_kind: None,
        open_asks: 0,
        provider_instance_id: "codex".to_owned(),
        model: "model".to_owned(),
    }
}

fn child_of(parent: &str, id: &str) -> ChildCard {
    ChildCard {
        parent_thread_id: Some(parent.to_owned()),
        ..card(id)
    }
}

#[test]
fn the_object_is_shared_across_threads() {
    let ffi = CardIndexes::new(None);
    let workers: Vec<_> = (0..4)
        .map(|worker| {
            let ffi = Arc::clone(&ffi);
            std::thread::spawn(move || {
                for i in 0..250 {
                    ffi.record_cards(vec![child_of("p", &format!("w{worker}-{i}"))])
                        .unwrap();
                    if i % 50 == 0 {
                        ffi.drain_notifications().unwrap();
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(ffi.card_count().unwrap(), 1000);
    assert_eq!(ffi.child_cards("p".to_owned()).unwrap().len(), 1000);
}

#[test]
fn child_list_keys_are_canonical() {
    for parent in ["t1", "goat2-remote:node-b:t1", "goat2-remote:uuid%2Dx:t"] {
        assert_eq!(
            child_list_key(parent.to_owned()),
            goat2_client_core::indexes::child_list_key(parent)
        );
    }
    assert_eq!(
        child_list_key("goat2-remote:uuid%2Dx:t".to_owned()),
        child_list_key("goat2-remote:uuid-x:t".to_owned())
    );
}
