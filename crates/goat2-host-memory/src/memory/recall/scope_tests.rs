use super::*;

#[test]
fn lane_d_mixed_project_shard_respects_per_entry_scope() {
    use goat2_contracts::MemoryFileKind;
    let temp = tempfile::tempdir().unwrap();
    let path = "episodic/2026-12-12/home.md";
    let file = temp.path().join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let hit = RecallSearchHit {
        hit: MemorySearchHit {
            external_source: None,
            path: path.into(),
            kind: MemoryFileKind::Episodic,
            line: 3,
            end_line: 3,
            excerpt: "rollout private".into(),
            match_kind: MemoryMatchKind::Exact,
            score: 10000,
            revision: "v1".into(),
            updated_at: "2026-12-12T00:00:00Z".into(),
        },
        semantic_cosine_bps: None,
    };
    std::fs::write(&file, "## 10:00 UTC · thread:one · project:alpha\n<!-- e:one src:user scope:project -->\n- rollout alpha\n## 11:00 UTC · thread:two · project:beta\n<!-- e:two src:user scope:project -->\n- rollout private\n").unwrap();
    let terms = ["rollout".to_owned()];
    let get =
        |project| enrich_shared_hit(Some(temp.path()), &hit, &terms, true, project, Some("one"));
    let chunks = get(Some("alpha"));
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].snippet.contains("alpha"));
    assert!(get(None).is_empty());
    std::fs::remove_file(file).unwrap();
    assert!(get(Some("alpha")).is_empty());
}

#[test]
fn project_and_thread_paths_require_matching_scope_even_on_fallback() {
    use super::enrich::in_session;
    assert!(in_session("projects/api.md", Some("api"), "one"));
    assert!(!in_session("projects/api.md", None, "one"));
    assert!(!in_session("projects/api.md", Some("web"), "one"));
    assert!(!in_session("threads/two.md", Some("api"), "one"));
    assert!(in_session("threads/one.md", None, "one"));
    assert!(in_session("concepts/release.md", None, "one"));
}
