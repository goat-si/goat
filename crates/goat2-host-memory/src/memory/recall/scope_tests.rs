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

#[tokio::test]
async fn p0_2_end_to_end_search_hybrid_to_recall_virtual_episodic_shared_cross_thread() {
    use chrono::Utc;
    use goat2_contracts::{ThreadId, ThreadKind};
    use std::collections::HashSet;
    use std::time::Duration;

    let temp = tempfile::tempdir().unwrap();
    let svc = crate::memory::MemoryService::open(temp.path().to_path_buf(), "mbp-hub", true, false)
        .unwrap();
    let shard_rel = "episodic/2026-12-26/mbp-hub.md";
    let shard_abs = svc.memory_root().join(shard_rel);
    std::fs::create_dir_all(shard_abs.parent().unwrap()).unwrap();
    let shard_body = concat!(
        "# Episodic Log — 2026-12-26 (device: mbp-hub)\n\n",
        "## 09:30 UTC · thread:thr-origin\n",
        "<!-- e:01JP02SHARED00000000000001 src:user observed:2026-12-26 scope:shared -->\n",
        "- Nebula deploy pipeline uses canary_gate_v9 before promoting production traffic.\n",
        "- Second bullet under same entry confirms canary_gate_v9 rollback threshold is 2 percent.\n",
    );
    std::fs::write(&shard_abs, shard_body).unwrap();
    svc.rebuild_index().await.unwrap();

    // Confirm search_hybrid indexes the virtual merged path `episodic/2026-12-26.md`.
    let search = svc
        .search_hybrid(goat2_memory::search::HybridSearchV2Request {
            query: "canary_gate_v9".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        search
            .hits
            .iter()
            .any(|h| h.path == "episodic/2026-12-26.md"),
        "expected virtual episodic path hit from search_hybrid, got: {:?}",
        search.hits
    );

    // Per-turn recall from a DIFFERENT thread must recall the shared episodic entry!
    let req = TurnRecallRequest {
        thread_id: ThreadId::from("thr-different"),
        turn_id: Some("turn-1".into()),
        memory_enabled: true,
        thread_kind: ThreadKind::User,
        ceiling: crate::memory::access::LaunchMemoryCeiling::KindDefault,
        incognito: false,
        is_continuation: false,
        is_bare_slash_command: false,
        bot_id: None,
        exclude_shared_memory: false,
        current_user_message: "What is our canary_gate_v9 rollback threshold?".into(),
        previous_user_message: None,
        project_key: None,
        cwd: None,
        prior_recall_turns: 0,
        brief_included_bot_notes: false,
    };
    let mut injected = HashSet::new();
    let out = recall_for_turn_with_backend(
        svc.as_ref(),
        &req,
        &mut injected,
        Utc::now(),
        Duration::from_secs(2),
    )
    .await
    .expect("shared episodic entry must be recalled cross-thread via virtual path");
    assert!(
        out.rendered_block.contains("canary_gate_v9"),
        "recalled block must include episodic hit:\n{}",
        out.rendered_block
    );
    assert!(
        out.chunks
            .iter()
            .any(|c| c.observed_date.as_deref() == Some("2026-12-26")),
        "recalled episodic chunk must preserve observed date: {:?}",
        out.chunks
    );
}

#[test]
fn p0_2_virtual_episodic_enforces_project_thread_and_bot_isolation() {
    use goat2_contracts::MemoryFileKind;

    let temp = tempfile::tempdir().unwrap();
    let shard = temp.path().join("episodic/2026-12-26/mbp-hub.md");
    std::fs::create_dir_all(shard.parent().unwrap()).unwrap();
    std::fs::write(
        &shard,
        concat!(
            "# Episodic Log — 2026-12-26 (device: mbp-hub)\n\n",
            "## 09:00 UTC · thread:thr-a\n",
            "<!-- e:01JISO1 src:user observed:2026-12-26 scope:shared -->\n",
            "- Shared zeus_token fact available everywhere.\n\n",
            "## 10:00 UTC · thread:thr-b · project:alpha\n",
            "<!-- e:01JISO2 src:user observed:2026-12-26 scope:project -->\n",
            "- Alpha private zeus_token secret_alpha detail.\n\n",
            "## 10:30 UTC · scope:shared · path:projects/gamma/part-2.md\n",
            "<!-- e:01JISO3 src:user observed:2026-12-26 scope:shared path:projects/gamma/part-2.md -->\n",
            "- Gamma part page zeus_token secret_gamma detail.\n\n",
            "## 11:00 UTC · thread:thr-only\n",
            "<!-- e:01JISO4 src:user observed:2026-12-26 scope:thread -->\n",
            "- Thread local zeus_token secret_thread detail.\n\n",
            "## 12:00 UTC · thread:thr-bot\n",
            "<!-- e:01JISO5 src:user observed:2026-12-26 scope:bot:ops -->\n",
            "- Bot private zeus_token secret_bot detail.\n",
        ),
    )
    .unwrap();

    let virtual_hit = RecallSearchHit {
        hit: MemorySearchHit {
            external_source: None,
            path: "episodic/2026-12-26.md".into(),
            kind: MemoryFileKind::Episodic,
            line: 3,
            end_line: 3,
            excerpt: "zeus_token".into(),
            match_kind: MemoryMatchKind::Exact,
            score: 10_000,
            revision: "v1".into(),
            updated_at: "2026-12-26T00:00:00Z".into(),
        },
        semantic_cosine_bps: None,
    };

    // Other thread, no project: sees ONLY shared entry (never alpha, gamma, thread-only, or bot).
    let chunks_other = enrich_shared_hit(
        Some(temp.path()),
        &virtual_hit,
        &["zeus_token".into(), "secret_alpha".into()],
        false,
        None,
        Some("thr-other"),
    );
    assert!(
        chunks_other
            .iter()
            .all(|c| !c.snippet.contains("secret_alpha")),
        "project:alpha entry must never leak when project is None: {chunks_other:?}"
    );
    let chunks_gamma_leak = enrich_shared_hit(
        Some(temp.path()),
        &virtual_hit,
        &["secret_gamma".into()],
        false,
        None,
        Some("thr-other"),
    );
    assert!(
        chunks_gamma_leak.is_empty(),
        "path:projects/gamma/part-2.md must stay isolated to project gamma"
    );
    let chunks_gamma_ok = enrich_shared_hit(
        Some(temp.path()),
        &virtual_hit,
        &["secret_gamma".into()],
        false,
        Some("gamma"),
        Some("thr-other"),
    );
    assert_eq!(chunks_gamma_ok.len(), 1);
    let chunks_thread_leak = enrich_shared_hit(
        Some(temp.path()),
        &virtual_hit,
        &["secret_thread".into()],
        false,
        None,
        Some("thr-other"),
    );
    assert!(
        chunks_thread_leak.is_empty(),
        "scope:thread entry must not leak to another thread"
    );
    let chunks_thread_ok = enrich_shared_hit(
        Some(temp.path()),
        &virtual_hit,
        &["secret_thread".into()],
        false,
        None,
        Some("thr-only"),
    );
    assert_eq!(chunks_thread_ok.len(), 1);
    let chunks_bot = enrich_shared_hit(
        Some(temp.path()),
        &virtual_hit,
        &["secret_bot".into()],
        false,
        None,
        Some("thr-bot"),
    );
    assert!(
        chunks_bot.is_empty(),
        "scope:bot:ops entry must never surface in shared recall"
    );
}

#[test]
fn p0_2_virtual_episodic_handles_large_shard_over_64kib_and_pure_semantic_hit() {
    use goat2_contracts::MemoryFileKind;

    let temp = tempfile::tempdir().unwrap();
    let shard = temp.path().join("episodic/2026-12-26/mbp-hub.md");
    std::fs::create_dir_all(shard.parent().unwrap()).unwrap();
    let mut content = String::from("# Episodic Log — 2026-12-26 (device: mbp-hub)\n\n");
    for i in 0..700 {
        content.push_str(&format!(
            "## 08:00 UTC · thread:thr-pad\n<!-- e:01JPAD{i:04} src:user observed:2026-12-26 scope:shared -->\n- Padding historical log line number {i:04} to push shard well past 64 KiB boundary.\n\n"
        ));
    }
    content.push_str(
        "## 19:45 UTC · thread:thr-late\n<!-- e:01JSEMANTIC99 src:user observed:2026-12-26 scope:shared -->\n- Orion cluster migrates to NVMe tier next quarter.\n",
    );
    assert!(content.len() > 64 * 1024 && content.len() < 256 * 1024);
    std::fs::write(&shard, &content).unwrap();

    // Pure semantic hit (zero lexical overlap with query term "storage") referencing entry via virtual excerpt.
    let sem_hit = RecallSearchHit {
        hit: MemorySearchHit {
            external_source: None,
            path: "episodic/2026-12-26.md".into(),
            kind: MemoryFileKind::Episodic,
            line: 705,
            end_line: 705,
            excerpt: "- [2026-12-26T19:45:00.000Z] (mbp-hub) <!-- mem:01JSEMANTIC99 --> Orion cluster migrates to NVMe tier next quarter.".into(),
            match_kind: MemoryMatchKind::Semantic,
            score: 8_500,
            revision: "v1".into(),
            updated_at: "2026-12-26T19:45:00Z".into(),
        },
        semantic_cosine_bps: Some(6_200),
    };
    let chunks = enrich_shared_hit(
        Some(temp.path()),
        &sem_hit,
        &["storage".into()],
        false,
        None,
        Some("thr-other"),
    );
    assert_eq!(
        chunks.len(),
        1,
        "pure semantic hit on >64KiB shard must resolve"
    );
    assert!(
        chunks[0]
            .snippet
            .contains("Orion cluster migrates to NVMe tier")
    );
    assert_eq!(chunks[0].observed_date.as_deref(), Some("2026-12-26"));
}

#[test]
fn p0_2_c_gate_r1_blocks_indented_spoofing_unverified_frontmatter_and_short_hijack() {
    use goat2_contracts::MemoryFileKind;

    let temp = tempfile::tempdir().unwrap();
    let shard = temp.path().join("episodic/2026-12-26/mbp-hub.md");
    std::fs::create_dir_all(shard.parent().unwrap()).unwrap();
    std::fs::write(
        &shard,
        concat!(
            "# Episodic Log — 2026-12-26 (device: mbp-hub)\n\n",
            "## 09:00 UTC · thread:thr-a · project:alpha\n",
            "<!-- e:01JSPOOF1 src:user observed:2026-12-26 scope:project -->\n",
            "- Alpha multiline note:\n",
            "  ## 09:05 UTC · scope:shared\n",
            "  <!-- e:01JSPOOF2 scope:shared -->\n",
            "  - spoofed_secret_payload_999 must stay private to alpha.\n\n",
            "## 10:00 UTC · thread:thr-only · scope:thread\n",
            "<!-- e:01JWIDEN src:user observed:2026-12-26 scope:shared -->\n",
            "- monotonic_thread_secret_777 must not widen from heading scope:thread.\n\n",
            "## 11:00 UTC · thread:thr-s\n",
            "<!-- e:01JSHORT src:user observed:2026-12-26 scope:shared -->\n",
            "- ok\n",
        ),
    )
    .unwrap();

    let unverified_shard = temp.path().join("episodic/2026-12-26/unverified.md");
    std::fs::write(
        &unverified_shard,
        concat!(
            "---\nprovenance: unverified\n---\n",
            "# Episodic Log — 2026-12-26 (device: unverified)\n\n",
            "## 12:00 UTC · thread:thr-u\n",
            "<!-- e:01JUNVERIF src:user observed:2026-12-26 scope:shared -->\n",
            "- unverified_shard_payload_888 must never surface on semantic hits.\n",
        ),
    )
    .unwrap();

    let jsonl_shard = temp.path().join("episodic/2026-12-26/legacy.jsonl");
    std::fs::write(
        &jsonl_shard,
        "{\"id\":\"01JJSONL1\",\"at\":\"2026-12-26T13:00:00Z\",\"deviceId\":\"legacy\",\"actor\":\"user\",\"scope\":\"shared\",\"text\":\"Legacy jsonl record about unrelated topic zebra_alpha.\"}\n",
    )
    .unwrap();

    let exact_hit = RecallSearchHit {
        hit: MemorySearchHit {
            external_source: None,
            path: "episodic/2026-12-26.md".into(),
            kind: MemoryFileKind::Episodic,
            line: 1,
            end_line: 1,
            excerpt: "- [2026-12-26T13:00:00Z] (legacy) <!-- mem:01JJSONL1 --> Legacy jsonl record about unrelated topic zebra_alpha.".into(),
            match_kind: MemoryMatchKind::Exact,
            score: 9_000,
            revision: "v1".into(),
            updated_at: "2026-12-26T00:00:00Z".into(),
        },
        semantic_cosine_bps: None,
    };
    assert!(
        enrich_shared_hit(
            Some(temp.path()),
            &exact_hit,
            &["spoofed_secret_payload_999".into()],
            false,
            None,
            Some("thr-other"),
        )
        .is_empty(),
        "indented continuation lines must never spoof scope:shared"
    );
    assert!(
        enrich_shared_hit(
            Some(temp.path()),
            &exact_hit,
            &["monotonic_thread_secret_777".into()],
            false,
            None,
            Some("thr-other"),
        )
        .is_empty(),
        "entry comment scope:shared must not loosen heading scope:thread"
    );
    assert!(
        enrich_shared_hit(
            Some(temp.path()),
            &exact_hit,
            &["totally_missing_term_xyz".into()],
            false,
            None,
            Some("thr-other"),
        )
        .is_empty(),
        "lexical/exact hit must not leak legacy JSONL via semantic_match"
    );
    let sem_unverified = RecallSearchHit {
        hit: MemorySearchHit {
            external_source: None,
            path: "episodic/2026-12-26.md".into(),
            kind: MemoryFileKind::Episodic,
            line: 1,
            end_line: 1,
            excerpt: "- [2026-12-26T12:00:00Z] (unverified) <!-- mem:01JUNVERIF --> unverified_shard_payload_888 looks ok".into(),
            match_kind: MemoryMatchKind::Semantic,
            score: 8_000,
            revision: "v1".into(),
            updated_at: "2026-12-26T00:00:00Z".into(),
        },
        semantic_cosine_bps: Some(6_500),
    };
    assert!(
        enrich_shared_hit(
            Some(temp.path()),
            &sem_unverified,
            &["unrelated_query".into()],
            false,
            None,
            Some("thr-other"),
        )
        .is_empty(),
        "unverified frontmatter shard must be skipped on semantic hits and short `- ok` must not hijack"
    );
}

#[tokio::test]
async fn vuln3_projectless_thread_with_matching_cwd_basename_cannot_recall_project_episodic_or_page()
 {
    use chrono::Utc;
    use goat2_contracts::{ThreadId, ThreadKind};
    use std::collections::HashSet;
    use std::time::Duration;

    // Confirm the cwd basename actually resolves to `"alpha"` as a ranking hint.
    assert_eq!(
        resolve_project_hint(None, Some("/tmp/alpha")).as_deref(),
        Some("alpha")
    );

    let temp = tempfile::tempdir().unwrap();
    let svc = crate::memory::MemoryService::open(temp.path().to_path_buf(), "mbp-hub", true, false)
        .unwrap();

    let shard_abs = svc.memory_root().join("episodic/2026-12-26/mbp-hub.md");
    std::fs::create_dir_all(shard_abs.parent().unwrap()).unwrap();
    std::fs::write(
        &shard_abs,
        concat!(
            "# Episodic Log — 2026-12-26 (device: mbp-hub)\n\n",
            "## 09:00 UTC · thread:thr-alpha-origin · project:alpha\n",
            "<!-- e:01JVULN3ALPHA0000000000001 src:user observed:2026-12-26 scope:project -->\n",
            "- Alpha project vuln3_secret_alpha_token must stay strictly private to project alpha.\n\n",
            "## 09:30 UTC · scope:shared · path:projects/alpha/part-2.md\n",
            "<!-- e:01JVULN3PART00000000000002 src:user observed:2026-12-26 scope:shared path:projects/alpha/part-2.md -->\n",
            "- Alpha part page vuln3_secret_alpha_part must stay strictly private to project alpha.\n\n",
            "## 10:00 UTC · thread:thr-alpha-origin\n",
            "<!-- e:01JVULN3SHARED000000000003 src:user observed:2026-12-26 scope:shared -->\n",
            "- Shared vuln3_shared_visible_token is legitimately visible across threads.\n",
        ),
    )
    .unwrap();

    let project_page = svc.memory_root().join("projects/alpha.md");
    std::fs::create_dir_all(project_page.parent().unwrap()).unwrap();
    std::fs::write(
        &project_page,
        "---\nid: project-alpha\nobserved: 2026-12-26\n---\n# Project Alpha\n\n## Current\n- Alpha page vuln3_secret_alpha_page must stay private to project alpha.\n",
    )
    .unwrap();

    svc.rebuild_index().await.unwrap();

    let make_req = |msg: &str, project_key: Option<&str>, cwd: Option<&str>| TurnRecallRequest {
        thread_id: ThreadId::from("thr-projectless-caller"),
        turn_id: Some("turn-1".into()),
        memory_enabled: true,
        thread_kind: ThreadKind::User,
        ceiling: crate::memory::access::LaunchMemoryCeiling::KindDefault,
        incognito: false,
        is_continuation: false,
        is_bare_slash_command: false,
        bot_id: None,
        exclude_shared_memory: false,
        current_user_message: msg.to_owned(),
        previous_user_message: None,
        project_key: project_key.map(str::to_owned),
        cwd: cwd.map(str::to_owned),
        prior_recall_turns: 0,
        brief_included_bot_notes: false,
    };

    // 1. Projectless thread in `/tmp/alpha` MUST NOT recall project:alpha episodic entry.
    let mut injected = HashSet::new();
    let out_episodic = recall_for_turn_with_backend(
        svc.as_ref(),
        &make_req(
            "Tell me about vuln3_secret_alpha_token",
            None,
            Some("/tmp/alpha"),
        ),
        &mut injected,
        Utc::now(),
        Duration::from_secs(2),
    )
    .await;
    assert!(
        out_episodic.is_none(),
        "cwd basename matching project key must never unlock project:<key> episodic entry: {out_episodic:?}"
    );

    // 2. Projectless thread in `/tmp/alpha` MUST NOT recall path:projects/alpha/... entry.
    let out_part = recall_for_turn_with_backend(
        svc.as_ref(),
        &make_req(
            "Tell me about vuln3_secret_alpha_part",
            None,
            Some("/tmp/alpha"),
        ),
        &mut injected,
        Utc::now(),
        Duration::from_secs(2),
    )
    .await;
    assert!(
        out_part.is_none(),
        "cwd basename matching project key must never unlock path:projects/<key>/... episodic entry: {out_part:?}"
    );

    // 3. Projectless thread in `/tmp/alpha` MUST NOT recall projects/alpha.md page.
    let out_page = recall_for_turn_with_backend(
        svc.as_ref(),
        &make_req(
            "Tell me about vuln3_secret_alpha_page",
            None,
            Some("/tmp/alpha"),
        ),
        &mut injected,
        Utc::now(),
        Duration::from_secs(2),
    )
    .await;
    assert!(
        out_page.is_none(),
        "cwd basename matching project key must never unlock projects/<key>.md: {out_page:?}"
    );

    // 4. Same projectless thread in `/tmp/alpha` STILL recalls `scope:shared` from the same shard.
    let out_shared = recall_for_turn_with_backend(
        svc.as_ref(),
        &make_req(
            "Tell me about vuln3_shared_visible_token",
            None,
            Some("/tmp/alpha"),
        ),
        &mut injected,
        Utc::now(),
        Duration::from_secs(2),
    )
    .await
    .expect("scope:shared episodic entry must still recall for projectless thread");
    assert!(
        out_shared
            .rendered_block
            .contains("vuln3_shared_visible_token")
    );

    // 5. Authoritative `project_key: Some("alpha")` DOES recall `project:alpha` episodic entry.
    let mut injected_auth = HashSet::new();
    let out_auth = recall_for_turn_with_backend(
        svc.as_ref(),
        &make_req(
            "Tell me about vuln3_secret_alpha_token",
            Some("alpha"),
            Some("/tmp/unrelated-dir"),
        ),
        &mut injected_auth,
        Utc::now(),
        Duration::from_secs(2),
    )
    .await
    .expect("authoritative project_key must recall its own project:<key> episodic entry");
    assert!(out_auth.rendered_block.contains("vuln3_secret_alpha_token"));
}

#[test]
fn a_thread_scoped_entry_stays_in_its_thread_inside_the_same_project() {
    let temp = tempfile::tempdir().unwrap();
    let day = temp.path().join("episodic/2026-12-26");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(
        day.join("home.md"),
        "## 10:00 UTC · thread:one · project:alpha\n<!-- e:own src:user scope:thread -->\n- zeus_token private note.\n\
         ## 11:00 UTC · thread:one · scope:thread · project:alpha\n<!-- e:head src:user -->\n- hera_token private note.\n\
         ## 12:00 UTC · thread:one · project:alpha\n<!-- e:team src:user scope:project -->\n- ares_token project note.\n",
    )
    .unwrap();
    std::fs::write(
        day.join("legacy.jsonl"),
        "{\"id\":\"j1\",\"at\":\"2026-12-26T13:00:00Z\",\"deviceId\":\"legacy\",\"actor\":\"user\",\"scope\":\"thread\",\
         \"path\":\"projects/alpha.md\",\"sourceId\":\"one\",\"text\":\"rhea_token private note.\"}\n",
    )
    .unwrap();
    let recalled = |term: &str, thread: &str| {
        let hit = RecallSearchHit {
            hit: MemorySearchHit {
                external_source: None,
                path: "episodic/2026-12-26.md".into(),
                kind: goat2_contracts::MemoryFileKind::Episodic,
                line: 3,
                end_line: 3,
                excerpt: term.into(),
                match_kind: MemoryMatchKind::Exact,
                score: 10_000,
                revision: "v1".into(),
                updated_at: "2026-12-26T00:00:00Z".into(),
            },
            semantic_cosine_bps: None,
        };
        let terms = [term.to_owned()];
        !enrich_shared_hit(
            Some(temp.path()),
            &hit,
            &terms,
            false,
            Some("alpha"),
            Some(thread),
        )
        .is_empty()
    };
    for private in ["zeus_token", "hera_token", "rhea_token"] {
        assert!(recalled(private, "one"), "{private} in its own thread");
        assert!(!recalled(private, "two"), "{private} in another thread");
    }
    assert!(recalled("ares_token", "two"), "project notes stay shared");
}
