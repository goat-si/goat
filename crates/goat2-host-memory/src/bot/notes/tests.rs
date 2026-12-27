use super::*;

#[test]
fn a_note_keeps_the_words_of_a_mark_and_drops_its_syntax() {
    let line = note_line(
        ":mark[배포는\n금요일]{rank=1} after the review",
        "2026-12-24",
        None,
        None,
    );
    assert_eq!(
        line.as_deref(),
        Some("- 2026-12-24: 배포는 금요일 after the review")
    );
}

#[test]
fn a_day_that_is_not_ascii_is_cut_between_characters() {
    for (day, cut) in [
        ("Thread: 게임엔진", "Thread: "),
        ("全体会議の記録", "全体会"),
        ("2026-12-2🚀", "2026-12-2"),
        ("오늘", "오늘"),
        ("2026-12-24T09:00:00Z", "2026-12-24"),
    ] {
        assert_eq!(
            note_line("점검", day, None, None),
            Some(format!("- {cut}: 점검"))
        );
    }
}

/// A file four times the tail: list keeps only the newest whole lines, the revision covers
/// the whole file and equals the one-shot digest, and a write checks against it.
#[test]
fn a_large_file_is_read_as_its_tail_with_a_whole_file_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.md");
    let mut text = String::new();
    let mut i = 0;
    while (text.len() as u64) < 4 * NOTES_SCAN_BYTES {
        text.push_str(&format!("- 2026-11-30: note number {i} é\n"));
        i += 1;
    }
    std::fs::write(&path, &text).unwrap();
    let listed = list(&path).unwrap();
    assert!(listed.truncated);
    assert_eq!(
        listed.revision.as_deref(),
        Some(revision_of(&text).as_str())
    );
    let last = listed.notes.last().unwrap();
    assert_eq!(last.text, format!("note number {} é", i - 1));
    let first = &listed.notes[0].text;
    let shown: usize = listed.notes.len();
    assert!(shown < i && first.starts_with("note number "), "{first}");
    let tail = read_tail(&path).unwrap().unwrap();
    assert!(tail.len() as u64 <= NOTES_SCAN_BYTES);
    assert!(tail.starts_with("- 2026-11-30: note number "));
    let snap = snapshot(&path, "").unwrap();
    assert_eq!(snap.revision, listed.revision);
    assert!(matches!(
        write(&path, "- a\n", Some("stale")),
        Err(WriteError::Changed)
    ));
    write(&path, "- a\n", listed.revision.as_deref()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "- a\n");
}

#[test]
fn the_streamed_revision_is_the_one_shot_digest() {
    for text in ["", "a", "- 2026-11-30: tea\n", &"x".repeat(200_000)] {
        let mut h = RevisionHasher::new();
        for piece in text.as_bytes().chunks(7) {
            h.update(piece);
        }
        assert_eq!(h.finish(), revision_of(text));
    }
}

#[test]
fn the_note_cap_counts_utf16_units_like_v1() {
    let line = note_line(&"😀".repeat(500), "2026-11-30", None, None).unwrap();
    let text = line.strip_prefix("- 2026-11-30: ").unwrap();
    assert_eq!(text.encode_utf16().count(), 500);
    assert_eq!(text.chars().count(), 250);
}

#[test]
fn an_edit_from_a_missing_file_never_overwrites_a_note_saved_since() {
    let dir = tempfile::tempdir().unwrap();
    let path = notes_path(dir.path(), "goat");
    assert_eq!(list(&path).unwrap().revision, None);
    append(&path, "Use tabs", "2026-11-28", Some("s1"), None).unwrap();
    assert!(matches!(
        write(&path, "my edit", None),
        Err(WriteError::Changed)
    ));
    assert!(std::fs::read_to_string(&path).unwrap().contains("Use tabs"));
    let rev = list(&path).unwrap().revision.unwrap();
    write(&path, "my edit", Some(&rev)).unwrap();
}

#[test]
fn recall_terms_follow_v1() {
    assert_eq!(recall_terms("보고서는"), vec!["보고서"]);
    assert_eq!(recall_terms("보고서를"), vec!["보고서"]);
    // A particle that does not fit the last syllable stays (v1 batchim rules).
    assert_eq!(recall_terms("나무은"), vec!["나무은"]);
    assert_eq!(recall_terms("김민수님께"), vec!["김민수"]);
    assert_eq!(
        recall_terms("What is the deploy-script for src/main.rs?"),
        vec!["deploy-script", "src/main.rs"]
    );
    assert_eq!(recall_terms("Deploy deploy DEPLOY"), vec!["deploy"]);
    assert_eq!(recall_terms("a b 우리 내용"), Vec::<String>::new());
}

#[test]
fn corrections_follow_the_chain_like_v1() {
    let lines = parse_lines(&format!(
        "{NOTES_HEADER}- 2026-11-28: Use tabs (asked in s1)\n- 2026-11-29: Use spaces (asked in s2) (replaces: \"Use tabs\")\n"
    ));
    // "Use tabs" no longer reads a current note: it leads to the note that replaced it.
    assert_eq!(note_named_by(&lines, "Use tabs"), Named::One(1));
    // A whole dated line counts by its text.
    assert_eq!(
        note_named_by(&lines, "- 2026-11-29: Use spaces"),
        Named::One(1)
    );
    assert_eq!(note_named_by(&lines, "Use semicolons"), Named::Alike(0));
}

#[test]
fn an_append_replaces_the_file_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = notes_path(dir.path(), "goat");
    append(&path, "Use tabs", "2026-11-28", Some("s1"), None).unwrap();
    append(
        &path,
        "Use spaces",
        "2026-11-29",
        Some("s2"),
        Some("Use tabs"),
    )
    .unwrap();
    let saved = append(
        &path,
        "Use two spaces",
        "2026-11-30",
        Some("s3"),
        Some("Use tabs"),
    )
    .unwrap();
    assert!(
        matches!(
            saved,
            Saved::Wrote {
                correction: Some("replaced"),
                ..
            }
        ),
        "{saved:?}"
    );
    let lines = parse_lines(&std::fs::read_to_string(&path).unwrap());
    let live: Vec<&str> = lines
        .iter()
        .filter(|l| l.replaced_by.is_none())
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(live, vec!["Use two spaces"], "the latest correction wins");
    let leftovers = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path() != path)
        .count();
    assert_eq!(leftovers, 0, "no temporary file left");
}

#[test]
fn correction_replaces_the_earlier_note() {
    let text = format!(
        "{NOTES_HEADER}- 2026-11-01: open PRs as drafts\n- 2026-11-02: open PRs ready (asked in in_1){}\n",
        replaces_marker("open PRs as drafts")
    );
    let lines = parse_lines(&text);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].replaced_by, Some(1));
    assert_eq!(lines[1].replaces.as_deref(), Some("open PRs as drafts"));
    let snap = select(&text, "", NOTES_SECTION_CHARS);
    assert!(!snap.standing.contains("- 2026-11-01: open PRs as drafts"));
    assert!(snap.standing.contains("open PRs ready"));
}

#[test]
fn older_notes_that_match_join_the_standing_ones() {
    let mut text = String::from(NOTES_HEADER);
    text.push_str("- 2026-01-01: the deploy key lives in vault path ops/deploy\n");
    for i in 0..400 {
        text.push_str(&format!(
            "- 2026-02-01: filler note number {i} about nothing much at all\n"
        ));
    }
    let snap = select(&text, "where is the deploy key?", NOTES_SECTION_CHARS);
    assert!(snap.matched.contains("vault path"));
    assert!(!snap.standing.contains("vault path"));
    assert!(snap.standing.contains("number 399"));
    assert!(snap.standing.chars().count() <= NOTES_RECENT_CHARS);
}

#[test]
fn append_writes_header_once_and_skips_a_repeated_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = notes_path(dir.path(), "goat");
    let first = append(
        &path,
        "  likes   short answers ",
        "2026-11-28T00:00:00Z",
        Some("call_1"),
        None,
    )
    .unwrap();
    assert!(matches!(first, Saved::Wrote { .. }));
    let again = append(
        &path,
        "likes short answers",
        "2026-11-28",
        Some("call_1"),
        None,
    )
    .unwrap();
    assert!(matches!(
        again,
        Saved::Unchanged {
            reason: "already_saved",
            ..
        }
    ));
    let fix = append(
        &path,
        "likes long answers",
        "2026-11-29",
        Some("call_2"),
        Some("likes short answers"),
    )
    .unwrap();
    assert!(matches!(
        fix,
        Saved::Wrote {
            correction: Some("replaced"),
            ..
        }
    ));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(NOTES_HEADER));
    assert_eq!(text.matches("# GOAT Bot notes").count(), 1);
    let snap = snapshot(&path, "").unwrap();
    assert_eq!(
        snap.standing,
        "- 2026-11-29: likes long answers (asked in call_2) (replaces: \"likes short answers\")"
    );
    assert!(snap.revision.is_some());
}

#[test]
fn missing_file_is_empty_and_a_directory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        snapshot(&dir.path().join("none.md"), "x").unwrap(),
        NotesSnapshot::default()
    );
    assert!(snapshot(dir.path(), "x").is_err());
}
