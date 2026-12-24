use serde_json::json;

use super::*;

#[test]
fn google_workspace_is_known_by_address_preset_and_id() {
    for (server, url, preset) in [
        (
            "work",
            Some("https://calendarmcp.googleapis.com/mcp/v1"),
            None,
        ),
        (
            "work",
            Some("https://GMAILMCP.googleapis.com./mcp/v1"),
            None,
        ),
        (
            "work",
            Some("https://proxy.example/mcp"),
            Some("google-drive"),
        ),
        ("google-sheets", None, None),
    ] {
        assert!(
            is_google_workspace_source(server, url, preset),
            "{server} {url:?}"
        );
    }
    for (server, url, preset) in [
        ("notion", Some("https://mcp.notion.com/mcp"), Some("notion")),
        (
            "work",
            Some("https://googleapis.com.evil.example/mcp"),
            None,
        ),
        ("work", Some("https://notgoogleapis.com/mcp"), None),
        ("work", None, None),
    ] {
        assert!(
            !is_google_workspace_source(server, url, preset),
            "{server} {url:?}"
        );
    }
}

#[test]
fn engine_tool_names_are_matched_in_every_spelling() {
    for name in [
        "mcp__google-calendar__list_events",
        "google-calendar.list_events",
        "gmail_goat.search_messages",
        "mcp__google-calendar_goat__list_events",
        "mcp__claude_ai_Google_Calendar__list_events",
        "mcp__claude_ai_Gmail__search_threads",
        "codex_apps.google_drive_fetch",
        "mcp_gmail_get_thread",
    ] {
        assert!(names_google_workspace_tool(name), "{name}");
    }
    for name in [
        "mcp__goat__goat_call",
        "notion.search",
        "Bash",
        "calendar.list",
    ] {
        assert!(!names_google_workspace_tool(name), "{name}");
    }
}

#[test]
fn only_requests_that_can_return_content_count() {
    let request = |method: &str| json!({"jsonrpc": "2.0", "id": 1, "method": method});
    for method in [
        "tools/call",
        "resources/read",
        "resources/list",
        "prompts/get",
        "new/method",
    ] {
        assert!(
            can_return_content(Some(&request(method)), false),
            "{method}"
        );
    }
    for method in [
        "initialize",
        "ping",
        "tools/list",
        "notifications/initialized",
    ] {
        assert!(
            !can_return_content(Some(&request(method)), false),
            "{method}"
        );
    }
    let batch = json!([request("ping"), request("tools/call")]);
    assert!(can_return_content(Some(&batch), false));
    assert!(!can_return_content(None, false));
    assert!(
        can_return_content(None, true),
        "a resumed stream replays answers"
    );
}

#[test]
fn a_mark_survives_a_restart_and_a_torn_line() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    assert!(!svc.has_private_output("thr-1"));
    svc.mark_private_output(["thr-1"]);
    svc.mark_private_output(["thr-1", "", "bad\nid"]);
    let path = dir.path().join(FILE_NAME);
    assert_eq!(fs::read_to_string(&path).unwrap(), "thr-1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::write(&path, "thr-1\nthr-cut").unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    svc.mark_private_output(["thr-2"]);
    let svc = ConnectorService::open(dir.path()).unwrap();
    assert!(svc.has_private_output("thr-1") && svc.has_private_output("thr-2"));
    assert!(!svc.has_private_output("thr-3"));
}

#[test]
fn unreadable_marks_count_every_thread_and_unsaved_ones_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    // A folder in the file's place can be neither read nor written.
    fs::create_dir(&path).unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    assert!(svc.has_private_output("thr-any"));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let svc = ConnectorService::open(dir.path()).unwrap();
    assert!(!svc.has_private_output("thr-1"));
    fs::create_dir(&path).unwrap();
    svc.mark_private_output(["thr-1"]);
    assert!(svc.has_private_output("thr-1"));
    fs::remove_dir(&path).unwrap();
    svc.mark_private_output(["thr-2"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "thr-1\nthr-2\n");
}

#[test]
fn a_result_that_names_a_marked_thread_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let listed = json!({"threads": [{"id": "thr-1", "latestAnswerExcerpt": "x"}, {"id": "thr-2"}]});
    assert!(!svc.names_private_output(&listed, "me"));
    svc.mark_private_output(["thr-2"]);
    assert!(svc.names_private_output(&listed, "me"));
    assert!(!svc.names_private_output(&listed, "thr-2"), "its own id");
    assert!(!svc.names_private_output(&json!({"text": "see thr-2"}), "me"));
}

#[test]
fn links_are_followed_over_any_distance_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let links = || {
        [
            ("root", "child"),
            ("child", "grandchild"),
            ("fork", "root"),
            ("other", "alone"),
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .to_vec()
    };
    assert!(!svc.has_linked_private_output("root", || unreachable!("nothing is marked")),);
    svc.mark_private_output(["grandchild"]);
    for thread in ["root", "child", "grandchild", "fork"] {
        assert!(svc.has_linked_private_output(thread, links), "{thread}");
    }
    for thread in ["other", "alone", "unknown"] {
        assert!(!svc.has_linked_private_output(thread, links), "{thread}");
    }
}

#[test]
fn transient_unreadable_marks_retry_and_distinguish_confirmed_marks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    // Block reads with a directory in the mark file's place.
    fs::create_dir(&path).unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();

    // Fail closed on memory, but do NOT claim a confirmed mark for unrelated threads.
    let status = svc.linked_private_output_status("thr-plain", Vec::new);
    assert_eq!(status, PrivateOutputStatus::Unreadable);
    assert!(status.blocks_memory());
    assert!(!status.is_confirmed_mark());
    assert!(svc.has_private_output("thr-plain"));

    // An in-memory mark added while unreadable is still recognized directly and across links.
    svc.mark_private_output(["thr-parent"]);
    assert_eq!(
        svc.linked_private_output_status("thr-parent", Vec::new),
        PrivateOutputStatus::Marked
    );
    assert_eq!(
        svc.linked_private_output_status("thr-child", || vec![(
            "thr-child".into(),
            "thr-parent".into()
        )]),
        PrivateOutputStatus::Marked
    );
    assert_eq!(
        svc.linked_private_output_status("thr-plain", Vec::new),
        PrivateOutputStatus::Unreadable
    );

    // Once the transient read error clears and the real disk file is readable, the next check
    // retries reading, loads prior disk marks, and clears the unreadable flag.
    fs::remove_dir(&path).unwrap();
    fs::write(&path, "thr-disk\n").unwrap();
    assert_eq!(
        svc.linked_private_output_status("thr-plain", Vec::new),
        PrivateOutputStatus::Clean
    );
    assert!(!svc.has_private_output("thr-plain"));
    assert_eq!(
        svc.linked_private_output_status("thr-disk", Vec::new),
        PrivateOutputStatus::Marked
    );
    assert_eq!(
        svc.linked_private_output_status("thr-parent", Vec::new),
        PrivateOutputStatus::Marked
    );
    // And the mark recorded during the unreadable window was flushed to disk on recovery.
    let reopened = ConnectorService::open(dir.path()).unwrap();
    assert!(reopened.has_private_output("thr-parent"));
    assert!(reopened.has_private_output("thr-disk"));
    assert!(!reopened.has_private_output("thr-plain"));
}

#[test]
fn linked_names_private_output_follows_card_links() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    svc.mark_private_output(["thr-parent"]);

    let links = || {
        vec![
            ("thr-child".into(), "thr-parent".into()),
            ("thr-side".into(), "thr-parent".into()),
        ]
    };
    let child_status = json!({"threadId": "thr-child", "lastExcerpt": "secret"});
    let side_list = json!({"threads": [{"threadId": "thr-side", "lastAnsweredLine": "secret"}]});
    let unrelated = json!({"threadId": "thr-other", "lastExcerpt": "plain"});

    assert_eq!(
        svc.linked_names_private_output_status(&child_status, "thr-reader", links),
        PrivateOutputStatus::Marked
    );
    assert_eq!(
        svc.linked_names_private_output_status(&side_list, "thr-reader", links),
        PrivateOutputStatus::Marked
    );
    // Reading one's own id does not self-mark via `except`.
    assert_eq!(
        svc.linked_names_private_output_status(&child_status, "thr-child", links),
        PrivateOutputStatus::Clean
    );
    assert_eq!(
        svc.linked_names_private_output_status(&unrelated, "thr-reader", links),
        PrivateOutputStatus::Clean
    );
}

#[test]
fn pending_edges_during_unreadable_replay_transitively_and_enforce_bound() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    fs::create_dir(&path).unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();

    // Record a transitive chain `thr-disk -> thr-a -> thr-b` and an unrelated edge `thr-x -> thr-y`.
    svc.record_pending_private_output_edges([
        ("thr-disk", "thr-a"),
        ("thr-a", "thr-b"),
        ("thr-x", "thr-y"),
    ]);

    // Recover the mark file containing only `thr-disk`.
    fs::remove_dir(&path).unwrap();
    fs::write(&path, "thr-disk\n").unwrap();

    assert_eq!(
        svc.linked_private_output_status("thr-b", Vec::new),
        PrivateOutputStatus::Marked
    );
    assert!(svc.has_private_output("thr-a"));
    assert!(svc.has_private_output("thr-b"));
    assert!(!svc.has_private_output("thr-x"));
    assert!(!svc.has_private_output("thr-y"));

    // Propagated marks are flushed to disk so they survive restart.
    let reopened = ConnectorService::open(dir.path()).unwrap();
    assert!(reopened.has_private_output("thr-a"));
    assert!(reopened.has_private_output("thr-b"));
    assert!(!reopened.has_private_output("thr-y"));

    // Bound check: exceeding MAX_PENDING_EDGES caps the buffer and fails closed instead of leaking.
    let cap_dir = tempfile::tempdir().unwrap();
    let cap_path = cap_dir.path().join(FILE_NAME);
    fs::create_dir(&cap_path).unwrap();
    let cap_svc = ConnectorService::open(cap_dir.path()).unwrap();
    let edges: Vec<(String, String)> = (0..=MAX_PENDING_EDGES + 5)
        .map(|i| (format!("src-{i}"), format!("dst-{i}")))
        .collect();
    cap_svc
        .record_pending_private_output_edges(edges.iter().map(|(a, b)| (a.as_str(), b.as_str())));
    let buffered = cap_svc
        .provenance
        .private_output
        .0
        .lock()
        .unwrap()
        .pending_edges
        .len();
    assert_eq!(buffered, MAX_PENDING_EDGES);

    fs::remove_dir(&cap_path).unwrap();
    fs::write(&cap_path, "src-0\n").unwrap();
    // Buffered edge src-0 -> dst-0 still propagates and persists, while overflow stays fail-closed
    // on memory extraction without writing false marks for unrelated threads.
    assert_eq!(
        cap_svc.linked_private_output_status("dst-0", Vec::new),
        PrivateOutputStatus::Marked
    );
    assert_eq!(
        cap_svc.linked_private_output_status("unrelated", Vec::new),
        PrivateOutputStatus::Unreadable
    );
    let cap_reopened = ConnectorService::open(cap_dir.path()).unwrap();
    assert!(cap_reopened.has_private_output("dst-0"));
    assert!(!cap_reopened.has_private_output("unrelated"));
}
