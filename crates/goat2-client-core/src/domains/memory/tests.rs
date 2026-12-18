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

#[test]
fn target_bucket_scope_writability_and_incomplete_then_complete_hydration_fences() {
    let mut store = MemoryStore::new("env-1");
    store
        .upsert_remote_entry(sample_entry(
            "e1",
            MemoryBucket::Shared,
            MemoryScope::Workspace,
            MemoryEntryKind::Rule,
            "sha256:v1",
            false,
        ))
        .expect("upsert shared e1");

    // R2-P1-3 regression A: InFlight shared edit MUST NOT overwrite a bot-scoped entry with same ID+rev!
    let shared_edit = store
        .queue_edit("e1", "sha256:v1", "Shared", "shared text", vec![], 1_000)
        .expect("queue shared edit");
    store
        .mark_mutation_in_flight(&shared_edit.mutation_id)
        .expect("in flight");
    store
        .upsert_remote_entry(sample_entry(
            "e1",
            MemoryBucket::Bot {
                bot_id: "bot-x".into(),
            },
            MemoryScope::Workspace,
            MemoryEntryKind::Rule,
            "sha256:v1",
            false,
        ))
        .expect("replace with bot entry same id+rev");
    assert!(matches!(
        store.ack_mutation(&shared_edit.mutation_id, Some("sha256:v2"), 1_200),
        Err(MemoryDomainError::RevisionMismatch { .. })
    ));
    assert_eq!(
        store.entry("e1").expect("bot entry intact").content,
        "Remembered content for e1"
    );

    // R2-P1-3 regression B: queued delete cannot dispatch after entry flips read-only at same rev!
    let mut writable = sample_entry(
        "e2",
        MemoryBucket::Shared,
        MemoryScope::Workspace,
        MemoryEntryKind::Fact,
        "sha256:r1",
        false,
    );
    store.upsert_remote_entry(writable.clone()).expect("e2");
    let queued_del = store
        .queue_delete("e2", "sha256:r1", None, 2_000)
        .expect("queue del");
    writable.read_only = true;
    store.upsert_remote_entry(writable).expect("flip read_only");
    assert!(matches!(
        store.mark_mutation_in_flight(&queued_del.mutation_id),
        Err(MemoryDomainError::ReadOnlyEntry { .. })
    ));

    // R2-P2 regression: incomplete empty hydration followed by complete empty hydration invalidates queued delete;
    // missing live entry on InFlight edit ACK returns NotFound instead of silently Committed.
    let e3 = sample_entry(
        "e3",
        MemoryBucket::Shared,
        MemoryScope::Personal,
        MemoryEntryKind::Fact,
        "sha256:z1",
        false,
    );
    store.upsert_remote_entry(e3.clone()).expect("e3");
    let del_e3 = store
        .queue_delete("e3", "sha256:z1", None, 3_000)
        .expect("queue del e3");
    store
        .hydrate_entries(vec![], true, Some("timeout".into()))
        .expect("incomplete empty");
    store
        .hydrate_entries(vec![], false, None)
        .expect("complete empty");
    assert!(matches!(
        store.mutation(&del_e3.mutation_id).expect("m").status,
        MemoryMutationStatus::Failed { .. }
    ));

    store.upsert_remote_entry(e3).expect("re-add e3");
    let edit_e3 = store
        .queue_edit("e3", "sha256:z1", "T", "body", vec![], 4_000)
        .expect("queue edit e3");
    store
        .mark_mutation_in_flight(&edit_e3.mutation_id)
        .expect("in flight");
    store.hydrate_entries(vec![], false, None).expect("removed");
    assert!(matches!(
        store.ack_mutation(&edit_e3.mutation_id, Some("sha256:z2"), 4_100),
        Err(MemoryDomainError::NotFound { .. })
    ));

    // Oversized revision rejected on upsert, ACK, and conflict failure; huge failure reason bounded.
    let huge_rev = "r".repeat(70_000);
    assert!(matches!(
        store.upsert_remote_entry(sample_entry(
            "e4",
            MemoryBucket::Shared,
            MemoryScope::Workspace,
            MemoryEntryKind::Fact,
            &huge_rev,
            false,
        )),
        Err(MemoryDomainError::InvalidEntryId { .. })
    ));
    let e5 = sample_entry(
        "e5",
        MemoryBucket::Shared,
        MemoryScope::Workspace,
        MemoryEntryKind::Fact,
        "sha256:e5",
        false,
    );
    store.upsert_remote_entry(e5).expect("e5");
    let m5 = store
        .queue_edit("e5", "sha256:e5", "T", "body", vec![], 5_000)
        .expect("queue m5");
    store
        .mark_mutation_in_flight(&m5.mutation_id)
        .expect("in flight m5");
    assert!(matches!(
        store.ack_mutation(&m5.mutation_id, Some(&huge_rev), 5_100),
        Err(MemoryDomainError::InvalidEntryId { .. })
    ));
    assert!(matches!(
        store.fail_mutation(&m5.mutation_id, "err", Some(huge_rev.clone())),
        Err(MemoryDomainError::InvalidEntryId { .. })
    ));
    let huge_reason = "f".repeat(70_000);
    store
        .fail_mutation(&m5.mutation_id, huge_reason, None)
        .expect("bounded fail");
    let drained = store.drain_changes(0);
    let max_change_cost = drained
        .changes
        .iter()
        .map(MemoryChange::byte_cost)
        .max()
        .unwrap_or(0);
    assert!(
        max_change_cost < 4_096,
        "unexpected oversized change cost: {max_change_cost}"
    );
}
