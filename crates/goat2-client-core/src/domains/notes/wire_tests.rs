//! Path, request, reply and outbox rules against the Notes contract.

use serde_json::{Value, json};

use super::*;

const REV: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn request(value: Value) -> Result<(String, Value), NotesWireError> {
    let request: NotesHubRequest = serde_json::from_value(value).expect("request shape");
    build_notes_hub_request("env-1", &request).map(|spec| {
        assert_eq!(spec.environment_id, "env-1");
        (
            spec.method,
            serde_json::from_str(&spec.params_json).expect("params"),
        )
    })
}

#[test]
fn note_paths_follow_the_contract() {
    for (raw, want) in [
        ("ideas.md", "ideas.md"),
        ("project/ideas.md", "project/ideas.md"),
        ("  ideas.md\n", "ideas.md"),
        (
            "cafe\u{301}/re\u{301}sume\u{301}.md",
            "caf\u{e9}/r\u{e9}sum\u{e9}.md",
        ),
        // A folder may be called notes; it is not a prefix to strip.
        ("notes/a.md", "notes/a.md"),
        ("a b.md", "a b.md"),
    ] {
        assert_eq!(canonical_note_path(raw).as_deref(), Ok(want), "{raw:?}");
    }
    let long_folder = format!("{}/a.md", "f".repeat(NOTE_FOLDER_MAX_UTF16 + 1));
    // Two UTF-16 units each.
    let long_name = format!("{}.md", "\u{1f410}".repeat(149));
    assert_eq!(long_name.encode_utf16().count(), 301);
    for raw in [
        "",
        ".md",
        "a.MD",
        "a.txt",
        "/a.md",
        "a//b.md",
        "a/b/c.md",
        "../a.md",
        ".hidden.md",
        ".attachments/a.md",
        "a /b.md",
        "a/ b.md",
        "a:b.md",
        "a\\b.md",
        "a\u{7f}.md",
        "a\0.md",
        &long_folder,
        &long_name,
    ] {
        assert!(canonical_note_path(raw).is_err(), "{raw:?}");
    }
    assert_eq!(canonical_note_folder(" Work ").as_deref(), Ok("Work"));
    assert!(canonical_note_folder("a/b").is_err());
    // A loose old row keeps its spelling.
    assert_eq!(note_outbox_path("a/b/cafe\u{301}.md"), "a/b/caf\u{e9}.md");
}

#[test]
fn embedded_files_resolve_only_inside_the_attachment_folder() {
    let file = ".attachments/0123456789abcdef.png";
    for (note, src) in [
        ("a.md", "/.attachments/0123456789abcdef.png"),
        ("a.md", ".attachments/0123456789abcdef.png"),
        ("work/a.md", "../.attachments/0123456789abcdef.png"),
        ("work/a.md", "./../%2Eattachments/0123456789abcdef.png"),
    ] {
        assert_eq!(
            resolve_note_file_path(note, src).as_deref(),
            Some(file),
            "{src}"
        );
    }
    for (note, src) in [
        ("a.md", "../.attachments/0123456789abcdef.png"),
        ("work/a.md", ".attachments/0123456789abcdef.png"),
        ("a.md", "https://x/.attachments/0123456789abcdef.png"),
        ("a.md", "//x/.attachments/0123456789abcdef.png"),
        ("a.md", ".attachments/0123456789ABCDEF.png"),
        ("a.md", ".attachments/0123456789abcdef.tar.gz"),
        ("a.md", ".attachments/%E0%A4"),
        ("a.md", ".attachments/%zz"),
        ("a.md", "b.md"),
    ] {
        assert_eq!(resolve_note_file_path(note, src), None, "{src}");
    }
}

#[test]
fn hub_requests_match_the_contract_shapes() {
    let cases = [
        (json!({"kind": "list"}), "notes.list", json!({})),
        (
            json!({"kind": "list", "folder": " Work "}),
            "notes.list",
            json!({"folder": "Work"}),
        ),
        (
            json!({"kind": "read", "path": "cafe\u{301}.md"}),
            "notes.read",
            json!({"path": "caf\u{e9}.md"}),
        ),
        // A create names its missing base instead of leaving it out.
        (
            json!({"kind": "write", "path": "a.md", "body": "x", "baseRevision": null}),
            "notes.write",
            json!({"path": "a.md", "body": "x", "baseRevision": null}),
        ),
        (
            json!({"kind": "write", "path": "a.md", "body": "x", "status": "doing", "baseRevision": REV}),
            "notes.write",
            json!({"path": "a.md", "body": "x", "status": "doing", "baseRevision": REV}),
        ),
        (
            json!({"kind": "update", "path": "a.md", "pinned": false,
                   "relate": {"threadId": "t1", "host": null}, "unrelate": {"threadId": "t2", "host": "mac"}}),
            "notes.update",
            json!({"path": "a.md", "pinned": false,
                   "relate": {"threadId": "t1", "host": null}, "unrelate": {"threadId": "t2", "host": "mac"}}),
        ),
        (
            json!({"kind": "move", "from": "a.md", "to": "b/a.md", "baseRevision": REV}),
            "notes.move",
            json!({"from": "a.md", "to": "b/a.md", "baseRevision": REV}),
        ),
        (
            json!({"kind": "delete", "path": "a.md", "baseRevision": REV}),
            "notes.delete",
            json!({"path": "a.md", "baseRevision": REV}),
        ),
        (json!({"kind": "subscribe"}), "notes.subscribe", json!({})),
        (
            json!({"kind": "start_work", "path": "a.md", "requestId": "r1",
                   "target": {"type": "host", "host": "mac", "projectPath": "/p"},
                   "modelSelection": {"instanceId": "codex", "model": "m"},
                   "workspace": {"type": "worktree", "baseRef": "main"}}),
            "notes.startWork",
            json!({"path": "a.md", "requestId": "r1",
                   "target": {"type": "host", "host": "mac", "projectPath": "/p"},
                   "modelSelection": {"instanceId": "codex", "model": "m"},
                   "workspace": {"type": "worktree", "baseRef": "main"}}),
        ),
        (
            json!({"kind": "start_work", "path": "a.md", "requestId": "r1",
                   "target": {"type": "hub", "projectId": "p"}, "workspace": {"type": "root"}}),
            "notes.startWork",
            json!({"path": "a.md", "requestId": "r1",
                   "target": {"type": "hub", "projectId": "p"}, "workspace": {"type": "root"}}),
        ),
        (
            json!({"kind": "work_targets"}),
            "notes.workTargets",
            json!({}),
        ),
        (
            json!({"kind": "work_target_projects", "host": " mac "}),
            "notes.workTargetProjects",
            json!({"host": "mac"}),
        ),
        (
            json!({"kind": "attach", "attachmentId": "up_1"}),
            "notes.attach",
            json!({"attachmentId": "up_1"}),
        ),
    ];
    for (input, method, params) in cases {
        assert_eq!(request(input), Ok((method.to_owned(), params)));
    }
}

#[test]
fn hub_requests_refuse_what_the_hub_would() {
    for bad in [
        json!({"kind": "read", "path": "a.txt"}),
        json!({"kind": "write", "path": "a.md", "body": "x", "baseRevision": "aaaa"}),
        json!({"kind": "delete", "path": "a.md", "baseRevision": ""}),
        json!({"kind": "start_work", "path": "a.md", "requestId": "r".repeat(129),
               "target": {"type": "hub", "projectId": "p"}}),
        json!({"kind": "start_work", "path": "a.md", "requestId": "r",
               "target": {"type": "hub", "projectId": " "}}),
        json!({"kind": "start_work", "path": "a.md", "requestId": "r",
               "target": {"type": "hub", "projectId": "p"}, "modelSelection": {"model": "m"}}),
        json!({"kind": "work_target_projects", "host": " "}),
    ] {
        assert!(request(bad.clone()).is_err(), "{bad}");
    }
    let body = "x".repeat(NOTE_HUB_BODY_MAX_BYTES + 1);
    assert_eq!(
        request(json!({"kind": "write", "path": "a.md", "body": body, "baseRevision": null})),
        Err(NotesWireError::BodyTooLarge {
            bytes: NOTE_HUB_BODY_MAX_BYTES as u64 + 1,
            max: NOTE_HUB_BODY_MAX_BYTES as u64,
        })
    );
    for unknown in [
        json!({"kind": "read", "path": "a.md", "machine": "m"}),
        json!({"kind": "rename", "path": "a.md"}),
    ] {
        assert!(serde_json::from_value::<NotesHubRequest>(unknown).is_err());
    }
}

#[test]
fn write_replies_are_saved_only_with_the_whole_document_of_that_note() {
    let document = json!({"path": "caf\u{e9}.md", "body": "hub", "revision": REV, "title": "t"});
    let read = |reply: Value| {
        classify_note_write_reply("cafe\u{301}.md", &reply.to_string()).expect("json reply")
    };
    let saved = NoteWriteReply::Saved {
        revision: REV.to_owned(),
    };
    for reply in [
        document.clone(),
        json!({"result": document}),
        json!({"result": {"note": document}, "error": null}),
    ] {
        assert_eq!(read(reply), saved);
    }
    let conflict = json!({"_tag": "NoteConflictError", "path": "caf\u{e9}.md", "current": document, "message": "changed"});
    for reply in [conflict.clone(), json!({"error": {"data": conflict}})] {
        let NoteWriteReply::Conflict {
            current_json,
            current_revision,
        } = read(reply)
        else {
            panic!("expected a conflict");
        };
        assert_eq!(current_revision, REV);
        assert_eq!(
            serde_json::from_str::<Value>(&current_json).ok(),
            Some(document.clone())
        );
    }
    assert_eq!(
        read(json!({"_tag": "NoteError", "reason": "exists", "message": "exists"})),
        NoteWriteReply::Exists
    );
    let mut other_note = document.clone();
    other_note["path"] = json!("other.md");
    let mut no_revision = document.clone();
    no_revision["revision"] = json!("short");
    for (reply, message) in [
        (
            json!({"_tag": "NoteError", "reason": "storage", "message": "disk full"}),
            "disk full",
        ),
        (json!({"error": "offline"}), "offline"),
        (
            json!({"error": {"message": "no"}, "result": document}),
            "no",
        ),
        (
            json!({"_tag": "NoteConflictError", "current": {"path": "x"}, "message": "changed"}),
            "changed",
        ),
        (other_note, "Note could not sync."),
        (no_revision, "Note could not sync."),
        (json!({}), "Note could not sync."),
    ] {
        assert_eq!(
            read(reply),
            NoteWriteReply::Retry {
                message: message.to_owned()
            }
        );
    }
    assert!(classify_note_write_reply("a.md", "<html>").is_err());
}

fn edit(body: &str, now_ms: u64) -> NoteOutboxEdit {
    NoteOutboxEdit {
        environment_id: "env-1".to_owned(),
        path: "cafe\u{301}.md".to_owned(),
        title: None,
        body: body.to_owned(),
        status: None,
        tags: Vec::new(),
        base_revision: Some("base".to_owned()),
        now_ms,
    }
}

#[test]
fn outbox_rules_keep_newer_edits_and_ignore_stale_clears() {
    let first = NoteOutboxRow::with_edit(None, edit("one", 100).validated().expect("valid"));
    assert_eq!(first.path, "caf\u{e9}.md");
    let sent = first.sent().expect("sent");
    assert!(sent.clone().sent().is_err());

    // An edit typed while the first is on its way keeps the base and gets a later version, even on a slow clock.
    let newer = NoteOutboxRow::with_edit(Some(&sent), edit("two", 50));
    assert_eq!(
        (
            newer.local_updated_at_ms,
            newer.in_flight,
            newer.base_revision.as_deref()
        ),
        (101, true, Some("base"))
    );
    // A failure of some other request releases nothing. The sent request's failure does.
    assert_eq!(newer.clone().clear_in_flight(Some(100), Some(99)), None);
    let cleared = newer
        .clone()
        .clear_in_flight(Some(100), Some(100))
        .expect("cleared");
    assert_eq!((cleared.in_flight, cleared.body.as_str()), (false, "two"));
    assert!(newer.clear_in_flight(Some(100), None).is_some());
    assert_eq!(cleared.clone().clear_in_flight(None, None), None);

    let conflicted = cleared.conflicted("{}".to_owned());
    assert!(conflicted.clone().sent().is_err());
    assert_eq!(conflicted.clone().resolved(false, None), Ok(None));
    let mine = conflicted
        .resolved(true, Some("hub".to_owned()))
        .expect("resolved")
        .expect("kept");
    assert_eq!(
        (
            mine.state,
            mine.base_revision.as_deref(),
            mine.conflict_remote_json.as_deref()
        ),
        (NoteOutboxState::Pending, Some("hub"), None)
    );
    assert!(mine.resolved(true, None).is_err());

    let mut invalid = edit("x", 1);
    invalid.status = Some("later".to_owned());
    assert!(invalid.validated().is_err());
    // The text under an old, looser path is not refused, because it may be the only copy.
    let mut loose = edit("x", 1);
    loose.path = "a/b/c.md".to_owned();
    assert_eq!(loose.validated().expect("kept").path, "a/b/c.md");
}

#[test]
fn clearing_a_host_drops_notes_drafts_and_conflicts() {
    let note = |version, body: &str| NoteRecord {
        note_id: "n1".to_owned(),
        environment_id: "env-1".to_owned(),
        kind: NoteItemKind::Note,
        title: "T".to_owned(),
        body: body.to_owned(),
        tags: Vec::new(),
        pinned: false,
        version,
        updated_at_ms: 1,
        content_hash: None,
    };
    let mut store = NotesStore::new("env-1");
    assert_eq!(store.clear_host(), 0);
    assert_eq!(store.pending_changes(), 0);
    store.upsert_remote_note(note(1, "a")).expect("note");
    store
        .edit_draft("n1", "T", "mine", Vec::new(), 2)
        .expect("draft");
    store.upsert_remote_note(note(2, "b")).expect("newer note");
    assert!(store.conflict("n1").is_some());
    store.drain_changes(0);

    assert_eq!(store.clear_host(), 2);
    assert!(store.note("n1").is_none() && store.draft("n1").is_none());
    assert!(store.active_conflicts().is_empty());
    assert_eq!(
        store.drain_changes(0).changes,
        [NotesChange::CatalogHydrated {
            note_count: 0,
            conflict_count: 0
        }]
    );
}
