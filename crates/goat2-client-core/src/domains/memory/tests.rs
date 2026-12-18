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
    store.hydrate_entries(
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
    );

    assert_eq!(store.known_bot_ids(), vec!["bot-alpha", "bot-beta"]);
    assert!(store.search_state().incomplete);

    // Filter shared bucket only.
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

    // Filter bot-alpha + fact kind.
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

    // Empty bot id is rejected.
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
fn revision_checked_edit_delete_and_remote_drift_detection() {
    let mut store = MemoryStore::new("env-1");
    store.upsert_remote_entry(sample_entry(
        "m1",
        MemoryBucket::Shared,
        MemoryScope::Workspace,
        MemoryEntryKind::Rule,
        "sha256:v1",
        false,
    ));
    store.upsert_remote_entry(sample_entry(
        "m_ro",
        MemoryBucket::Shared,
        MemoryScope::Workspace,
        MemoryEntryKind::Fact,
        "sha256:ro",
        true,
    ));

    // Read-only entry refuses mutation.
    assert!(matches!(
        store.queue_edit("m_ro", "sha256:ro", "t", "c", vec![], 1_000),
        Err(MemoryDomainError::ReadOnlyEntry { .. })
    ));

    // Stale expected_revision is rejected.
    assert_eq!(
        store.queue_edit("m1", "sha256:v0", "t", "new content", vec![], 1_000),
        Err(MemoryDomainError::RevisionMismatch {
            entry_id: "m1".into(),
            expected_revision: "sha256:v0".into(),
            actual_revision: "sha256:v1".into(),
        })
    );

    // Valid edit queues mutation and commits on ack.
    let m_edit = store
        .queue_edit(
            "m1",
            "sha256:v1",
            "Updated Rule",
            "Always run clippy",
            vec!["CI".into()],
            2_000,
        )
        .expect("queue edit");
    assert_eq!(m_edit.request.method, "memory.edit");
    store
        .mark_mutation_in_flight(&m_edit.mutation_id)
        .expect("in flight");
    store
        .ack_mutation(&m_edit.mutation_id, Some("sha256:v2"), 2_500)
        .expect("ack edit");
    let updated = store.entry("m1").expect("updated entry");
    assert_eq!(updated.revision, "sha256:v2");
    assert_eq!(updated.content, "Always run clippy");

    // Queue a delete at v2, then simulate remote updating entry to v3 before dispatch -> Conflict!
    let m_del = store
        .queue_delete("m1", "sha256:v2", Some("obsolete".into()), 3_000)
        .expect("queue delete");
    assert_eq!(m_del.request.method, "memory.forget");

    store.upsert_remote_entry(sample_entry(
        "m1",
        MemoryBucket::Shared,
        MemoryScope::Workspace,
        MemoryEntryKind::Rule,
        "sha256:v3",
        false,
    ));
    assert_eq!(
        store.mutation(&m_del.mutation_id).expect("mutation").status,
        MemoryMutationStatus::Conflict {
            actual_revision: "sha256:v3".into()
        }
    );
}

#[test]
fn undo_queued_mutation_and_size_caps() {
    let mut store = MemoryStore::new("env-1");
    store.upsert_remote_entry(sample_entry(
        "m1",
        MemoryBucket::Shared,
        MemoryScope::Personal,
        MemoryEntryKind::Preference,
        "sha256:v1",
        false,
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

    let queued = store
        .queue_delete("m1", "sha256:v1", None, 1_500)
        .expect("queue delete");
    store.cancel_mutation(&queued.mutation_id).expect("cancel");
    assert_eq!(
        store.mutation(&queued.mutation_id).expect("m").status,
        MemoryMutationStatus::Cancelled
    );
    assert!(store.pending_mutations().is_empty());
}
