//! Deterministic unit tests for the `notes` domain store.

use super::*;

fn sample_note(id: &str, title: &str, version: u64, pinned: bool, tags: &[&str]) -> NoteRecord {
    NoteRecord {
        note_id: id.into(),
        environment_id: "env-1".into(),
        kind: NoteItemKind::Note,
        title: title.into(),
        body: format!("body of {title}"),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        pinned,
        version,
        updated_at_ms: version * 1_000,
        content_hash: Some(format!("hash-{version}")),
    }
}

#[test]
fn optimistic_concurrency_rejects_stale_expected_version() {
    let mut store = NotesStore::new("env-1");
    store.hydrate_catalog(vec![sample_note("n1", "Design", 3, false, &["arch"])]);

    assert_eq!(
        store.build_save_request("n1", 2, "Design v2", "new body", &["arch".into()]),
        Err(NotesDomainError::RevisionConflict {
            note_id: "n1".into(),
            expected_version: 2,
            actual_version: 3,
        })
    );

    let req = store
        .build_save_request("n1", 3, "Design v4", "new body", &["Arch".into()])
        .expect("matching version builds save request");
    assert_eq!(req.method, "notes.update");
    assert!(req.params_json.contains("\"expectedVersion\":3"));
    assert!(req.params_json.contains("\"arch\""));
}

#[test]
fn draft_conflict_detection_and_all_three_resolutions() {
    let mut store = NotesStore::new("env-1");
    store.upsert_remote_note(sample_note("n1", "Spec", 1, false, &["m1"]));

    // Local draft edits from version 1.
    store
        .edit_draft("n1", "Spec Local", "local edits", vec!["m1".into()], 2_000)
        .expect("edit draft");

    // Remote advances to version 2 with diverging content -> conflict flagged!
    store.upsert_remote_note(NoteRecord {
        body: "remote edits".into(),
        version: 2,
        updated_at_ms: 2_500,
        ..sample_note("n1", "Spec Remote", 2, false, &["m1"])
    });
    let conflict = store.conflict("n1").expect("conflict recorded");
    assert_eq!(conflict.base_version, 1);
    assert_eq!(conflict.remote_version, 2);

    // Saving stale draft directly is refused with RevisionConflict.
    assert!(matches!(
        store.build_save_draft_request("n1"),
        Err(NotesDomainError::RevisionConflict {
            expected_version: 1,
            actual_version: 2,
            ..
        })
    ));

    // KeepLocal rebases draft to version 2 and emits overwrite RPC.
    let keep_local = store
        .resolve_conflict("n1", NoteConflictResolution::KeepLocal, 3_000)
        .expect("keep local");
    assert!(store.conflict("n1").is_none());
    let req = keep_local.request.expect("keep local RPC");
    assert!(req.params_json.contains("\"expectedVersion\":2"));
    assert_eq!(store.draft("n1").expect("draft").base_version, 2);

    // Trigger another conflict for SaveAsCopy.
    store.upsert_remote_note(NoteRecord {
        body: "remote v3".into(),
        version: 3,
        ..sample_note("n1", "Spec v3", 3, false, &["m1"])
    });
    let save_copy = store
        .resolve_conflict("n1", NoteConflictResolution::SaveAsCopy, 4_000)
        .expect("save as copy");
    assert_eq!(save_copy.copy_title.as_deref(), Some("Spec Local (Copy)"));
    assert_eq!(save_copy.request.expect("copy RPC").method, "notes.create");

    // Trigger conflict for KeepRemote -> drops draft, emits no write RPC.
    store
        .edit_draft("n1", "Local 4", "x", vec![], 5_000)
        .expect("draft");
    store.upsert_remote_note(NoteRecord {
        body: "remote v4".into(),
        version: 4,
        ..sample_note("n1", "Spec v4", 4, false, &[])
    });
    let keep_remote = store
        .resolve_conflict("n1", NoteConflictResolution::KeepRemote, 6_000)
        .expect("keep remote");
    assert!(keep_remote.request.is_none());
    assert!(store.draft("n1").is_none());
}

#[test]
fn tag_and_search_filtering_is_deterministic() {
    let mut store = NotesStore::new("env-1");
    let mut artifact = sample_note("a1", "Chart Artifact", 2, true, &["viz", "release"]);
    artifact.kind = NoteItemKind::Artifact;
    store.hydrate_catalog(vec![
        sample_note("n1", "Release Checklist", 5, false, &["release", "ops"]),
        sample_note("n2", "Scratchpad", 4, false, &["draft"]),
        artifact,
    ]);

    assert_eq!(store.all_tags(), vec!["draft", "ops", "release", "viz"]);

    store.set_filter(NoteFilter {
        query: "release".into(),
        required_tags: vec!["RELEASE".into()],
        kind: None,
        pinned_only: false,
    });
    let filtered = store.filtered_notes();
    // Pinned artifact sorts first, then unpinned note.
    let ids: Vec<&str> = filtered.iter().map(|n| n.note_id.as_str()).collect();
    assert_eq!(ids, vec!["a1", "n1"]);

    store.set_filter(NoteFilter {
        query: String::new(),
        required_tags: vec![],
        kind: Some(NoteItemKind::Artifact),
        pinned_only: true,
    });
    assert_eq!(store.filtered_notes().len(), 1);
    assert_eq!(store.filtered_notes()[0].note_id, "a1");
}

#[test]
fn invalid_title_body_and_tags_are_rejected() {
    let store = NotesStore::new("env-1");
    assert_eq!(
        store.build_create_request(NoteItemKind::Note, "   ", "body", &[]),
        Err(NotesDomainError::EmptyTitle)
    );
    assert!(matches!(
        store.build_create_request(NoteItemKind::Note, "ok", "body", &["bad tag".into()]),
        Err(NotesDomainError::InvalidTag { .. })
    ));
    let huge = "x".repeat(MAX_NOTE_BODY_BYTES + 1);
    assert!(matches!(
        store.build_create_request(NoteItemKind::Note, "ok", &huge, &[]),
        Err(NotesDomainError::ContentTooLarge { .. })
    ));
}
