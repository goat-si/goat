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
    store
        .hydrate_catalog(vec![sample_note("n1", "Design", 3, false, &["arch"])])
        .expect("hydrate");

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
fn draft_conflict_resolution_uses_latest_edits_and_preserves_copy_draft() {
    let mut store = NotesStore::new("env-1");
    store
        .upsert_remote_note(sample_note("n1", "Spec", 1, false, &["m1"]))
        .expect("upsert");

    // Local draft edits from version 1 -> "first draft".
    store
        .edit_draft("n1", "Spec Local", "first draft", vec!["m1".into()], 2_000)
        .expect("edit draft");

    // Remote advances to version 2 with diverging content -> conflict flagged!
    store
        .upsert_remote_note(NoteRecord {
            body: "remote edits".into(),
            version: 2,
            updated_at_ms: 2_500,
            ..sample_note("n1", "Spec Remote", 2, false, &["m1"])
        })
        .expect("remote v2");
    assert_eq!(store.conflict("n1").expect("conflict").base_version, 1);

    // P1-6 regression: subsequent draft edit updates conflict snapshot and resolution payload!
    store
        .edit_draft(
            "n1",
            "Spec Latest",
            "latest draft",
            vec!["m1".into()],
            2_800,
        )
        .expect("edit after conflict");
    assert_eq!(
        store.conflict("n1").expect("conflict").local_body,
        "latest draft"
    );

    // Saving stale draft directly is still refused with RevisionConflict.
    assert!(matches!(
        store.build_save_draft_request("n1"),
        Err(NotesDomainError::RevisionConflict {
            expected_version: 1,
            actual_version: 2,
            ..
        })
    ));

    // KeepLocal emits latest draft body (NOT stale "first draft").
    let keep_local = store
        .resolve_conflict("n1", NoteConflictResolution::KeepLocal, 3_000)
        .expect("keep local");
    let req = keep_local.request.expect("keep local RPC");
    assert!(req.params_json.contains("latest draft"));
    assert!(req.params_json.contains("\"expectedVersion\":2"));

    // Trigger another conflict, edit again, and resolve with SaveAsCopy:
    // MUST emit newest edit AND keep draft recoverable until write succeeds!
    store
        .upsert_remote_note(NoteRecord {
            body: "remote v3".into(),
            version: 3,
            ..sample_note("n1", "Spec v3", 3, false, &["m1"])
        })
        .expect("remote v3");
    store
        .edit_draft(
            "n1",
            "Spec Copy Src",
            "newest copy body",
            vec!["m1".into()],
            3_500,
        )
        .expect("edit again");
    let save_copy = store
        .resolve_conflict("n1", NoteConflictResolution::SaveAsCopy, 4_000)
        .expect("save as copy");
    assert_eq!(
        save_copy.copy_title.as_deref(),
        Some("Spec Copy Src (Copy)")
    );
    let copy_req = save_copy.request.expect("copy RPC");
    assert_eq!(copy_req.method, "notes.create");
    assert!(copy_req.params_json.contains("newest copy body"));
    assert_eq!(
        store.draft("n1").expect("draft preserved").body,
        "newest copy body"
    );

    // KeepRemote drops draft cleanly.
    store
        .upsert_remote_note(NoteRecord {
            body: "remote v4".into(),
            version: 4,
            ..sample_note("n1", "Spec v4", 4, false, &[])
        })
        .expect("remote v4");
    let keep_remote = store
        .resolve_conflict("n1", NoteConflictResolution::KeepRemote, 6_000)
        .expect("keep remote");
    assert!(keep_remote.request.is_none());
    assert!(store.draft("n1").is_none());
}

#[test]
fn environment_isolation_and_id_bounds_reject_foreign_or_oversized_records() {
    let mut store = NotesStore::new("env-1");
    store
        .upsert_remote_note(sample_note("n1", "Local", 1, false, &[]))
        .expect("local");

    let mut foreign = sample_note("n2", "Foreign", 1, false, &[]);
    foreign.environment_id = "env-2".into();
    assert!(matches!(
        store.upsert_remote_note(foreign.clone()),
        Err(NotesDomainError::EnvironmentMismatch { .. })
    ));
    assert!(matches!(
        store.hydrate_catalog(vec![sample_note("n3", "Ok", 1, false, &[]), foreign]),
        Err(NotesDomainError::EnvironmentMismatch { .. })
    ));
    // Atomic failure: existing catalog untouched.
    assert!(store.note("n1").is_some());
    assert!(store.note("n3").is_none());

    // Oversized note ID is rejected so 64 KiB drain budget cannot be blown by a single ID.
    let huge_id = "x".repeat(2_000);
    assert!(matches!(
        store.upsert_remote_note(sample_note(&huge_id, "Huge", 1, false, &[])),
        Err(NotesDomainError::InvalidNoteId { .. })
    ));
}

#[test]
fn tag_and_search_filtering_is_deterministic() {
    let mut store = NotesStore::new("env-1");
    let mut artifact = sample_note("a1", "Chart Artifact", 2, true, &["viz", "release"]);
    artifact.kind = NoteItemKind::Artifact;
    store
        .hydrate_catalog(vec![
            sample_note("n1", "Release Checklist", 5, false, &["release", "ops"]),
            sample_note("n2", "Scratchpad", 4, false, &["draft"]),
            artifact,
        ])
        .expect("hydrate");

    assert_eq!(store.all_tags(), vec!["draft", "ops", "release", "viz"]);

    store.set_filter(NoteFilter {
        query: "release".into(),
        required_tags: vec!["RELEASE".into()],
        kind: None,
        pinned_only: false,
    });
    let filtered = store.filtered_notes();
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
