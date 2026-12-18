//! Deterministic unit tests for the `memory` domain store.

use super::*;

fn sample_entry(
    id: &str,
    bucket: MemoryBucket,
    scope: MemoryScope,
    kind: MemoryEntryKind,
    rev: &str,
    read_only: bool,
) -> MemoryEntry {
    MemoryEntry {
        entry_id: id.into(),
        environment_id: "env-1".into(),
        bucket,
        scope,
        kind,
        title: format!("Title {id}"),
        content: format!("Remembered content for {id}"),
        tags: vec!["rust".into()],
        revision: rev.into(),
        updated_at_ms: 1_000,
        read_only,
    }
}

#[test]
fn shared_vs_bot_browser_and_search_filtering() {
    let mut store = MemoryStore::new("env-1");
    store
        .hydrate_entries(
            vec![
                sample_entry(
                    "m1",
                    MemoryBucket::Shared,
                    MemoryScope::Workspace,
                    MemoryEntryKind::Rule,
                    "sha256:aaa",
                    false,
                ),
                sample_entry(
                    "m2",
                    MemoryBucket::Bot {
                        bot_id: "bot-alpha".into(),
                    },
                    MemoryScope::Personal,
                    MemoryEntryKind::Fact,
                    "sha256:bbb",
                    false,
                ),
                sample_entry(
                    "m3",
                    MemoryBucket::Bot {
                        bot_id: "bot-beta".into(),
                    },
                    MemoryScope::Workspace,
                    MemoryEntryKind::Rule,
                    "sha256:ccc",
                    true,
                ),
            ],
            true,
            Some("index_building".into()),
        )
        .expect("hydrate");

    assert_eq!(store.known_bot_ids(), vec!["bot-alpha", "bot-beta"]);
    assert!(store.search_state().incomplete);

    store
        .set_search_state(Some(MemoryBucket::Shared), MemoryScope::All, None, "")
        .expect("set shared filter");
    assert_eq!(
        store
            .list_entries()
            .iter()
            .map(|e| e.entry_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1"]
    );

    store
        .set_search_state(
            Some(MemoryBucket::Bot {
                bot_id: "bot-alpha".into(),
            }),
            MemoryScope::Personal,
            Some(MemoryEntryKind::Fact),
            "m2",
        )
        .expect("set bot filter");
    assert_eq!(store.list_entries().len(), 1);
    assert_eq!(store.list_entries()[0].entry_id, "m2");

    assert_eq!(
        store.set_search_state(
            Some(MemoryBucket::Bot {
                bot_id: "   ".into(),
            }),
            MemoryScope::All,
            None,
            "",
        ),
        Err(MemoryDomainError::InvalidBotId)
    );
}

#[test]
fn mutation_state_machine_rejects_cancelled_and_stale_late_acks() {
    let mut store = MemoryStore::new("env-1");
    store
        .upsert_remote_entry(sample_entry(
            "m1",
            MemoryBucket::Shared,
            MemoryScope::Workspace,
            MemoryEntryKind::Rule,
            "sha256:v1",
            false,
        ))
        .expect("upsert");

    // P1-7 regression A: cancelled delete MUST NOT delete entry if acked afterward.
    let m_del = store
        .queue_delete("m1", "sha256:v1", Some("obsolete".into()), 1_000)
        .expect("queue delete");
    store.cancel_mutation(&m_del.mutation_id).expect("cancel");
    assert!(matches!(
        store.ack_mutation(&m_del.mutation_id, None, 1_100),
        Err(MemoryDomainError::InvalidMutationTransition { .. })
    ));
    assert!(store.entry("m1").is_some());

    // P1-7 regression B: InFlight edit based on v1 MUST NOT overwrite remote v3 on late ACK!
    let m_edit = store
        .queue_edit(
            "m1",
            "sha256:v1",
            "Old Edit",
            "stale content",
            vec![],
            2_000,
        )
        .expect("queue edit");
    store
        .mark_mutation_in_flight(&m_edit.mutation_id)
        .expect("in flight");
    store
        .upsert_remote_entry(sample_entry(
            "m1",
            MemoryBucket::Shared,
            MemoryScope::Workspace,
            MemoryEntryKind::Rule,
            "sha256:v3",
            false,
        ))
        .expect("remote v3");
    assert_eq!(
        store.ack_mutation(&m_edit.mutation_id, Some("sha256:v2"), 2_500),
        Err(MemoryDomainError::RevisionMismatch {
            entry_id: "m1".into(),
            expected_revision: "sha256:v1".into(),
            actual_revision: "sha256:v3".into(),
        })
    );
    assert_eq!(store.entry("m1").expect("e").revision, "sha256:v3");
    assert_eq!(
        store.mutation(&m_edit.mutation_id).expect("m").status,
        MemoryMutationStatus::Conflict {
            actual_revision: "sha256:v3".into()
        }
    );

    // Valid edit commits and duplicate ACK is an idempotent no-op.
    let m_ok = store
        .queue_edit("m1", "sha256:v3", "Fresh", "fresh content", vec![], 3_000)
        .expect("queue fresh");
    store
        .mark_mutation_in_flight(&m_ok.mutation_id)
        .expect("in flight");
    store
        .ack_mutation(&m_ok.mutation_id, Some("sha256:v4"), 3_100)
        .expect("ack 1");
    store
        .ack_mutation(&m_ok.mutation_id, Some("sha256:v4"), 3_200)
        .expect("duplicate ack is harmless");
    assert_eq!(store.entry("m1").expect("e").revision, "sha256:v4");

    // Terminal mutation rejects fail_mutation.
    assert!(matches!(
        store.fail_mutation(&m_ok.mutation_id, "late err", None),
        Err(MemoryDomainError::InvalidMutationTransition { .. })
    ));
}

#[test]
fn environment_isolation_and_authoritative_removal_invalidate_queued_mutations() {
    let mut store = MemoryStore::new("env-1");
    store
        .upsert_remote_entry(sample_entry(
            "m1",
            MemoryBucket::Shared,
            MemoryScope::Workspace,
            MemoryEntryKind::Fact,
            "sha256:v1",
            false,
        ))
        .expect("upsert");

    // P1-8 regression: foreign environment rejected atomically.
    let mut foreign = sample_entry(
        "m2",
        MemoryBucket::Shared,
        MemoryScope::Workspace,
        MemoryEntryKind::Fact,
        "sha256:v1",
        false,
    );
    foreign.environment_id = "env-2".into();
    assert!(matches!(
        store.upsert_remote_entry(foreign.clone()),
        Err(MemoryDomainError::EnvironmentMismatch { .. })
    ));
    assert!(matches!(
        store.hydrate_entries(vec![foreign], false, None),
        Err(MemoryDomainError::EnvironmentMismatch { .. })
    ));
    assert!(store.entry("m1").is_some());

    // P2 regression: authoritative empty hydration invalidates queued mutations so they cannot dispatch.
    let queued = store
        .queue_delete("m1", "sha256:v1", None, 1_500)
        .expect("queue delete");
    store
        .hydrate_entries(vec![], false, None)
        .expect("empty authoritative hydrate");
    assert!(matches!(
        store.mutation(&queued.mutation_id).expect("m").status,
        MemoryMutationStatus::Failed { .. }
    ));
    assert!(matches!(
        store.mark_mutation_in_flight(&queued.mutation_id),
        Err(MemoryDomainError::InvalidMutationTransition { .. })
    ));
}

#[test]
fn read_only_and_size_caps_are_enforced() {
    let mut store = MemoryStore::new("env-1");
    store
        .upsert_remote_entry(sample_entry(
            "m1",
            MemoryBucket::Shared,
            MemoryScope::Personal,
            MemoryEntryKind::Preference,
            "sha256:v1",
            false,
        ))
        .expect("m1");
    store
        .upsert_remote_entry(sample_entry(
            "m_ro",
            MemoryBucket::Shared,
            MemoryScope::Workspace,
            MemoryEntryKind::Fact,
            "sha256:ro",
            true,
        ))
        .expect("ro");

    assert!(matches!(
        store.queue_edit("m_ro", "sha256:ro", "t", "c", vec![], 1_000),
        Err(MemoryDomainError::ReadOnlyEntry { .. })
    ));
    let huge = "a".repeat(MAX_MEMORY_CONTENT_BYTES + 1);
    assert!(matches!(
        store.queue_edit("m1", "sha256:v1", "t", huge, vec![], 1_000),
        Err(MemoryDomainError::ContentTooLarge { .. })
    ));
    assert_eq!(
        store.queue_edit("m1", "sha256:v1", "t", "   ", vec![], 1_000),
        Err(MemoryDomainError::EmptyContent)
    );
}
