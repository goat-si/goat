use super::*;
use crate::error::ClientCoreError;
use crate::indexes::CardIndexes;
use goat2_client_core::{StreamScope, ThreadKey};
use std::sync::Arc;

#[test]
fn poisoned_reducer_and_projector_handles_return_poisoned_error() {
    let reducer = FeedReducerHandle::new();
    let r = Arc::clone(&reducer);
    let _ = std::thread::spawn(move || {
        let _guard = r.inner.lock().unwrap();
        panic!("intentional poison");
    })
    .join();
    assert_eq!(reducer.revision(), Err(ClientCoreError::Poisoned));
    assert_eq!(reducer.reset(), Err(ClientCoreError::Poisoned));

    let scope = StreamScope::Thread {
        key: ThreadKey {
            account_generation: 1,
            environment_id: "env".into(),
            machine_id: None,
            thread_id: "t-poison".into(),
        },
    };
    let projector = RowProjectorHandle::new(scope, FfiProjectorOptions::default());
    let p = Arc::clone(&projector);
    let _ = std::thread::spawn(move || {
        let _guard = p.inner.lock().unwrap();
        panic!("intentional poison");
    })
    .join();
    assert_eq!(
        projector.issued_revision(),
        Err(RowProjectorError::Poisoned)
    );
    assert_eq!(
        projector.drain_into_store(FeedReducerHandle::new(), 1024),
        Err(RowProjectorError::Poisoned)
    );
}

#[test]
fn concurrent_drain_into_store_is_serialized_and_monotonic() {
    let scope = StreamScope::Thread {
        key: ThreadKey {
            account_generation: 1,
            environment_id: "env".into(),
            machine_id: None,
            thread_id: "t-concurrent".into(),
        },
    };
    let indexes = CardIndexes::new(None);
    let store = FeedReducerHandle::new();
    let projector = RowProjectorHandle::new(scope, FfiProjectorOptions::default());
    let entries: Vec<FfiFeedEntry> = (0..120)
        .map(|i| FfiFeedEntry::Row {
            row: FfiEntryRow {
                key: format!("row-{i}"),
                body: FfiRowBody::User {
                    pending: None,
                    timestamp: None,
                    meta: None,
                    actions: None,
                },
                text: Some(FfiTextLane {
                    base: 0,
                    value: format!("payload-{i}-{}", "x".repeat(64)),
                }),
                output: None,
                live: None,
                hide_while_blank: false,
            },
        })
        .collect();
    projector.set_entries(entries, indexes).unwrap();

    let mut threads = Vec::new();
    for _ in 0..4 {
        let p = Arc::clone(&projector);
        let s = Arc::clone(&store);
        threads.push(std::thread::spawn(move || {
            let mut applied = 0usize;
            loop {
                match p.drain_into_store(Arc::clone(&s), 256).unwrap() {
                    FfiDrainOutcome::Empty => break,
                    FfiDrainOutcome::Applied { .. } => applied += 1,
                    FfiDrainOutcome::RejectedAndReset { .. } => {
                        panic!("concurrent serialized drains must never diverge");
                    }
                }
            }
            applied
        }));
    }
    let total_applied: usize = threads.into_iter().map(|t| t.join().unwrap()).sum();
    assert!(
        total_applied > 1,
        "small budget should split into multiple batches"
    );
    assert_eq!(store.row_count().unwrap(), 120);
    assert_eq!(
        store.revision().unwrap(),
        projector.issued_revision().unwrap()
    );
}
