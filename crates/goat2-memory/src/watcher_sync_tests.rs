use super::*;
use chrono::TimeZone;
use tempfile::TempDir;

fn make_edit(path: &str, content: &str) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "test".to_owned(),
        source: None,
    }
}

#[test]
fn create_only_write_refuses_concurrent_create_before_publish() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let mut req = make_edit("projects/undo.md", "restored\n");
    req.base_revision = Some(String::new());
    crate::io::before_publish(|path| fs::write(path, "concurrent\n").unwrap());

    let err = store.write_file(req).unwrap_err();
    match err {
        MemoryError::Conflict {
            current_revision,
            current_content,
        } => {
            assert_eq!(current_revision, revision_for(b"concurrent\n"));
            assert_eq!(current_content, "concurrent\n");
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("projects/undo.md")).unwrap(),
        "concurrent\n"
    );
    assert!(
        fs::read_dir(dir.path().join("projects"))
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".tmp."))
    );
}

#[test]
fn create_only_write_succeeds_when_absent() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let mut req = make_edit("projects/undo.md", "restored\n");
    req.base_revision = Some(String::new());
    assert!(store.write_file(req).unwrap().created);
    assert_eq!(
        fs::read_to_string(dir.path().join("projects/undo.md")).unwrap(),
        "restored\n"
    );
}

#[cfg(unix)]
#[test]
fn create_only_write_refuses_concurrent_symlink() {
    let dir = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let target = outside.path().join("target.md");
    fs::write(&target, "outside\n").unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let mut req = make_edit("projects/undo.md", "restored\n");
    req.base_revision = Some(String::new());
    let link_target = target.clone();
    crate::io::before_publish(move |path| std::os::unix::fs::symlink(link_target, path).unwrap());
    assert!(matches!(
        store.write_file(req),
        Err(MemoryError::SymlinkRefused { .. })
    ));
    assert_eq!(fs::read_to_string(target).unwrap(), "outside\n");
    assert!(
        fs::symlink_metadata(dir.path().join("projects/undo.md"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn apply_remote_ops_and_snapshot_track_exact_written_and_removed_disk_paths() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_c = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
    let mut c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

    // A writes two pages, appends an episodic shard, and deletes one page.
    a.write_file(make_edit("projects/alpha.md", "# Alpha\n- Keep me.\n"))
        .unwrap();
    a.write_file(make_edit("projects/temp.md", "# Temp\n- Remove me.\n"))
        .unwrap();
    let ep_path = a
        .append_episodic_record(
            "2026-12-02",
            EpisodicRecord {
                id: "ep-track-1".to_owned(),
                at: "2026-12-02T10:00:00Z".to_owned(),
                device_id: "dev-a".to_owned(),
                actor: "user".to_owned(),
                scope: "shared".to_owned(),
                path: Some("projects/alpha.md".to_owned()),
                source_id: None,
                text: "Tracked remote episodic entry.".to_owned(),
            },
        )
        .unwrap();
    let (ops1, _) = a
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();
    let out1 = b.apply_remote_ops(&ops1, 1000).unwrap();
    assert_eq!(
        out1.written_paths,
        vec![
            ep_path.clone(),
            "projects/alpha.md".to_owned(),
            "projects/temp.md".to_owned()
        ]
    );
    assert!(out1.removed_paths.is_empty());

    // A removes projects/temp.md and forgets a sentence in projects/alpha.md.
    a.remove_file("projects/temp.md", "ui").unwrap();
    let (ops2, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    let out2 = b.apply_remote_ops(&ops2, 2000).unwrap();
    assert!(out2.written_paths.is_empty());
    assert_eq!(out2.removed_paths, vec!["projects/temp.md".to_owned()]);

    // Concurrent edit creates a conflict file tracked in written_paths.
    a.write_file(make_edit("projects/alpha.md", "# Alpha\n- From A.\n"))
        .unwrap();
    b.write_file(make_edit("projects/alpha.md", "# Alpha\n- From B.\n"))
        .unwrap();
    let (ops_conflict, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    let out_conflict = b.apply_remote_ops(&ops_conflict, 3000).unwrap();
    assert_eq!(out_conflict.conflicts_created, 1);
    assert!(
        out_conflict
            .written_paths
            .iter()
            .any(|p| p.starts_with("conflicts/")),
        "expected conflict file in written_paths: {:?}",
        out_conflict.written_paths
    );

    // Snapshot into C reports written paths cleanly.
    let chunks = a.build_snapshot(256 * 1024).unwrap();
    let mut snap_written = BTreeSet::new();
    for (idx, ch) in chunks.iter().enumerate() {
        let snap_out = c
            .apply_snapshot_chunk(
                &ch.files,
                &ch.forgotten_lines,
                &ch.vector,
                idx + 1 == chunks.len(),
                4000,
            )
            .unwrap();
        snap_written.extend(snap_out.written_paths);
    }
    assert!(snap_written.contains("projects/alpha.md"));
    assert!(snap_written.contains(&ep_path));
}

#[test]
fn record_external_change_syncs_edits_and_deletes_and_blocks_secrets() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

    // 1. External editor creates projects/obsidian.md on A.
    let v1 = "# Obsidian Note\n- External edit v1.\n";
    fs::create_dir_all(dir_a.path().join("projects")).unwrap();
    fs::write(dir_a.path().join("projects/obsidian.md"), v1).unwrap();
    let run1 = a
        .record_external_change("projects/obsidian.md", Some(v1), "external-editor")
        .unwrap();
    assert!(run1.is_some());

    // Sync A -> B: B receives the externally edited file cleanly.
    let (ops1, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert_eq!(ops1.len(), 1);
    assert_eq!(ops1[0].kind, MemoryOpKind::Put);
    let out1 = b.apply_remote_ops(&ops1, 1000).unwrap();
    assert_eq!(out1.written_paths, vec!["projects/obsidian.md".to_owned()]);
    assert_eq!(
        b.read_file("projects/obsidian.md", false).unwrap().content,
        v1
    );

    // 2. Rapid follow-up edit with `record_history = false` STILL emits a Pen 2 sync op!
    let v2 = "# Obsidian Note\n- External edit v2 within coalesce window.\n";
    fs::write(dir_a.path().join("projects/obsidian.md"), v2).unwrap();
    let run2 = a
        .record_external_change_with_history(
            "projects/obsidian.md",
            Some(v2),
            "external-editor",
            false,
        )
        .unwrap();
    assert!(run2.is_none());
    let (ops2, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert_eq!(ops2.len(), 1);
    assert_eq!(ops2[0].kind, MemoryOpKind::Put);
    b.apply_remote_ops(&ops2, 2000).unwrap();
    assert_eq!(
        b.read_file("projects/obsidian.md", false).unwrap().content,
        v2
    );

    // 3. External edit containing a secret MUST NOT emit a Pen 2 sync op.
    let secret_body = "Token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n";
    fs::write(dir_a.path().join("projects/secret.md"), secret_body).unwrap();
    let secret_run = a
        .record_external_change("projects/secret.md", Some(secret_body), "external-editor")
        .unwrap();
    assert!(secret_run.is_none());
    let (secret_ops, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert!(
        secret_ops.is_empty(),
        "secrets must never be queued for sync"
    );

    // 4. External deletion of projects/obsidian.md on A emits Delete op and converges on B!
    fs::remove_file(dir_a.path().join("projects/obsidian.md")).unwrap();
    let del_run = a
        .record_external_change("projects/obsidian.md", None, "external-editor")
        .unwrap();
    assert!(del_run.is_some());
    let (ops3, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert_eq!(ops3.len(), 1);
    assert_eq!(ops3[0].kind, MemoryOpKind::Delete);
    let out3 = b.apply_remote_ops(&ops3, 3000).unwrap();
    assert_eq!(out3.removed_paths, vec!["projects/obsidian.md".to_owned()]);
    assert_eq!(out3.conflicts_created, 0);
    assert!(b.read_file("projects/obsidian.md", false).is_err());
}

#[test]
fn prune_expired_episodic_syncs_and_converges_without_resurrection_or_conflicts() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_c = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
    let mut c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

    // Seed an old shared episodic shard, an old bot episodic shard, and a fresh shard on A.
    let old_shared = a
        .append_episodic_record(
            "2026-10-01",
            EpisodicRecord {
                id: "ep-old-shared".to_owned(),
                at: "2026-10-01T10:00:00Z".to_owned(),
                device_id: "dev-a".to_owned(),
                actor: "user".to_owned(),
                scope: "shared".to_owned(),
                path: Some("projects/alpha.md".to_owned()),
                source_id: None,
                text: "Expired shared secret note xylophone.".to_owned(),
            },
        )
        .unwrap();
    let fresh_shared = a
        .append_episodic_record(
            "2026-12-01",
            EpisodicRecord {
                id: "ep-fresh-shared".to_owned(),
                at: "2026-12-01T10:00:00Z".to_owned(),
                device_id: "dev-a".to_owned(),
                actor: "user".to_owned(),
                scope: "shared".to_owned(),
                path: Some("projects/alpha.md".to_owned()),
                source_id: None,
                text: "Fresh recent note stays intact.".to_owned(),
            },
        )
        .unwrap();

    let bot_old_path = "bots/ops-bot/episodic/2026-10-01/dev-a.md";
    let bot_old_md = "# Episodic Log — 2026-10-01 (device: dev-a)\n\n## 09:00 UTC · scope:bot:ops-bot\n<!-- e:01JE9BOTOLD000000000000001 at:2026-10-01T09:00:00Z device:dev-a actor:user observed:2026-10-01 scope:bot:ops-bot -->\n- Expired bot canary note quicksilver.\n";
    atomic_write(dir_a.path(), Path::new(bot_old_path), bot_old_md.as_bytes()).unwrap();
    a.record_local_episodic_append(bot_old_path, bot_old_md)
        .unwrap();

    // Sync initial shards A -> B.
    let (init_ops, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&init_ops, 1000).unwrap();
    assert!(
        b.read_file("episodic/2026-10-01.md", false)
            .unwrap()
            .content
            .contains("xylophone")
    );
    assert!(
        b.read_file(bot_old_path, false)
            .unwrap()
            .content
            .contains("quicksilver")
    );

    // Capture a stale pre-prune AppendEpisodic op to test anti-resurrection later.
    let stale_append = MemorySyncOp {
        op_id: "dev-offline:1".to_owned(),
        origin: "dev-offline".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 100, c: 0 },
        path: old_shared.clone(),
        kind: MemoryOpKind::AppendEpisodic,
        content_sha256: None,
        body: Some(
            serde_json::to_string(&EpisodicRecord {
                id: "ep-stale-resurrect".to_owned(),
                at: "2026-10-01T11:00:00Z".to_owned(),
                device_id: "dev-offline".to_owned(),
                actor: "user".to_owned(),
                scope: "shared".to_owned(),
                path: None,
                source_id: None,
                text: "Stale zombie note must not resurrect.".to_owned(),
            })
            .unwrap(),
        ),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };

    // Prune expired shards (> 30d) on A.
    let now = Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap();
    let prune_res = a
        .prune_expired_episodic(MemoryEpisodicRetention::Days30, now)
        .unwrap();
    assert_eq!(prune_res.pruned_shards, 2);
    assert_eq!(
        prune_res.modified_paths,
        vec![bot_old_path.to_owned(), old_shared.clone()]
    );
    assert_eq!(prune_res.tombstone_ids.len(), 2);

    // Sync prune ops A -> B.
    let (prune_ops, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert!(
        prune_ops.iter().any(|op| op.kind == MemoryOpKind::Forget),
        "prune must emit Forget ops"
    );
    assert!(
        prune_ops.iter().any(|op| op.kind == MemoryOpKind::Put),
        "prune must emit stub Put ops"
    );
    let apply_out = b.apply_remote_ops(&prune_ops, 5000).unwrap();
    assert_eq!(apply_out.conflicts_created, 0);
    assert_eq!(
        apply_out.written_paths,
        vec![bot_old_path.to_owned(), old_shared.clone()]
    );

    // Both A and B have identical provenance stubs and zero expired plaintext!
    for (label, store) in [("A", &a), ("B", &b)] {
        let shared_raw = fs::read_to_string(store.root().join(&old_shared)).unwrap();
        assert!(is_pruned_stub(&shared_raw), "{label} shared stub missing");
        assert!(
            !shared_raw.contains("xylophone"),
            "{label} leaked expired shared text"
        );

        let bot_raw = fs::read_to_string(store.root().join(bot_old_path)).unwrap();
        assert!(is_pruned_stub(&bot_raw), "{label} bot stub missing");
        assert!(
            !bot_raw.contains("quicksilver"),
            "{label} leaked expired bot text"
        );

        let fresh_raw = fs::read_to_string(store.root().join(&fresh_shared)).unwrap();
        assert!(
            fresh_raw.contains("Fresh recent note stays intact."),
            "{label}"
        );
    }

    // Stale AppendEpisodic arriving on B after pruning MUST NOT resurrect raw entries!
    b.apply_remote_ops(&[stale_append], 6000).unwrap();
    let b_shared_after = fs::read_to_string(b.root().join(&old_shared)).unwrap();
    assert!(is_pruned_stub(&b_shared_after));
    assert!(!b_shared_after.contains("zombie"));

    // Snapshot from A to brand-new Peer C also delivers the pruned stubs cleanly!
    let chunks = a.build_snapshot(256 * 1024).unwrap();
    for (idx, ch) in chunks.iter().enumerate() {
        let snap_out = c
            .apply_snapshot_chunk(
                &ch.files,
                &ch.forgotten_lines,
                &ch.vector,
                idx + 1 == chunks.len(),
                7000,
            )
            .unwrap();
        assert_eq!(snap_out.conflicts_created, 0);
    }
    let c_shared = fs::read_to_string(c.root().join(&old_shared)).unwrap();
    assert!(is_pruned_stub(&c_shared));
    assert!(!c_shared.contains("xylophone"));
    let c_bot = fs::read_to_string(c.root().join(bot_old_path)).unwrap();
    assert!(is_pruned_stub(&c_bot));
    assert!(!c_bot.contains("quicksilver"));
}

#[test]
fn remote_sync_bot_episodic_shard_indexes_in_bot_scope_only_and_not_shared_scope() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

    let bot_shard = episodic::bot_shard_logical_path("ops-bot", "2026-12-02", "dev-a").unwrap();
    assert_eq!(bot_shard, "bots/ops-bot/episodic/2026-12-02/dev-a.md");

    let entry_md = "\
# Episodic Log — 2026-12-02 (device: dev-a)

## 14:30 UTC · scope:bot:ops-bot
<!-- e:01JE9BOTSYNC00000000000001 at:2026-12-02T14:30:00Z device:dev-a actor:user observed:2026-12-02 scope:bot:ops-bot -->
- Verify cobalt_nebula canary metrics before promoting Seoul cluster.
";
    atomic_write(dir_a.path(), Path::new(&bot_shard), entry_md.as_bytes()).unwrap();
    a.record_local_episodic_append(&bot_shard, entry_md)
        .unwrap();

    // Sync A -> B.
    let (ops, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].kind, MemoryOpKind::AppendEpisodic);
    assert_eq!(ops[0].path, bot_shard);

    let out = b.apply_remote_ops(&ops, 2000).unwrap();
    assert_eq!(out.written_paths, vec![bot_shard.clone()]);

    // Verify shared episodic directory was NOT created or polluted on B!
    assert!(!b.root().join("episodic").exists());
    assert!(b.read_file("episodic/2026-12-02.md", false).is_err());

    // Verify FTS5 indexed the exact bot shard path on B immediately (without needing rebuild_index).
    let fts_hits = b.index.query_fts("\"cobalt_nebula\"", 10).unwrap();
    assert_eq!(fts_hits.len(), 1);
    assert_eq!(fts_hits[0].path, bot_shard);

    // Search in `ops-bot` scope finds the synced bot episodic shard!
    let bot_hits = b
        .search_v2(
            HybridSearchV2Request {
                query: "cobalt_nebula canary".to_owned(),
                bot_id: Some("ops-bot".to_owned()),
                exclude_shared_memory: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert_eq!(bot_hits.hits.len(), 1);
    assert_eq!(bot_hits.hits[0].path, bot_shard);

    // Search in shared scope (`bot_id: None, include_bots: false`) MUST NOT see it!
    let shared_hits = b
        .search_v2(
            HybridSearchV2Request {
                query: "cobalt_nebula canary".to_owned(),
                bot_id: None,
                include_bots: false,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert!(
        shared_hits.hits.is_empty(),
        "bot episodic shard must never leak into shared scope: {:?}",
        shared_hits.hits
    );

    // Search in a different bot's scope MUST NOT see it!
    let other_bot_hits = b
        .search_v2(
            HybridSearchV2Request {
                query: "cobalt_nebula canary".to_owned(),
                bot_id: Some("finance-bot".to_owned()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert!(other_bot_hits.hits.is_empty());

    // Rebuild index preserves the bot episodic shard in FTS5!
    b.rebuild_index().unwrap();
    let fts_after_rebuild = b.index.query_fts("\"cobalt_nebula\"", 10).unwrap();
    assert_eq!(fts_after_rebuild.len(), 1);
    assert_eq!(fts_after_rebuild[0].path, bot_shard);
}

#[test]
fn remote_ops_and_snapshot_reject_secrets_and_caps_without_wedging_healthy_sync() {
    let dir = TempDir::new().unwrap();
    let cfg = MemoryStoreConfig {
        l1_file_max_bytes: 256,
        page_max_bytes: 512,
        episodic_shard_max_bytes: 512,
        files_target_bytes: 512,
        files_hard_bytes: 768,
        ..Default::default()
    };
    let mut store = MemoryStore::open_with_config(dir.path(), "dev-local", cfg).unwrap();

    let fake_secret = concat!("gh", "p_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
    let make_op = |seq: u64, hlc_ms: u64, kind: MemoryOpKind, path: &str, body: Option<String>| {
        MemorySyncOp {
            op_id: format!("op-remote-{seq}"),
            origin: "dev-remote".to_owned(),
            seq,
            hlc: MemoryHlc { ms: hlc_ms, c: 0 },
            path: path.to_owned(),
            kind,
            content_sha256: body.as_deref().map(|b| sha256_hex(b.as_bytes())),
            body,
            forget_target: None,
            base_hlc: None,
            base_origin: None,
        }
    };

    // 1. Remote Put containing a secret MUST be rejected without writing to disk,
    //    indexing into FTS5, storing for relay, or wedging subsequent healthy ops!
    let op1_secret_put = make_op(
        1,
        1000,
        MemoryOpKind::Put,
        "MEMORY.md",
        Some(format!("# Leaked\n- secret_canary_put {fake_secret}\n")),
    );
    // 2. Remote AppendEpisodic containing a secret MUST be rejected cleanly.
    let op2_secret_ep = make_op(
        2,
        1010,
        MemoryOpKind::AppendEpisodic,
        "episodic/2026-12-06/dev-remote.md",
        Some(format!(
            "- [2026-12-06T10:00:00Z] (dev-remote/ep-sec-1) secret_canary_ep {fake_secret}\n"
        )),
    );
    // 3. Remote Put exceeding per-file l1_file_max_bytes (256) MUST be rejected cleanly.
    let op3_oversize_l1 = make_op(3, 1020, MemoryOpKind::Put, "USER.md", Some("x".repeat(400)));
    // 4. Subsequent healthy Put from the SAME origin MUST still apply cleanly (no wedge).
    let op4_healthy = make_op(
        4,
        1030,
        MemoryOpKind::Put,
        "projects/healthy.md",
        Some("# Healthy\n- healthy_canary_sync\n".to_owned()),
    );
    // 5. Remote Put exceeding store files_hard_bytes (768) via two large pages:
    //    first fits (450B), second pushes total > 768B and MUST be rejected cleanly.
    let op5_fits_budget = make_op(
        5,
        1040,
        MemoryOpKind::Put,
        "projects/p1.md",
        Some("a".repeat(450)),
    );
    let op6_over_budget = make_op(
        6,
        1050,
        MemoryOpKind::Put,
        "projects/p2.md",
        Some("b".repeat(450)),
    );
    // 6. Healthy tiny Put after budget rejection MUST still advance sync cleanly.
    let op7_tiny_ok = make_op(
        7,
        1060,
        MemoryOpKind::Put,
        "projects/tiny.md",
        Some("ok\n".to_owned()),
    );

    let batch = vec![
        op1_secret_put,
        op2_secret_ep,
        op3_oversize_l1,
        op4_healthy,
        op5_fits_budget,
        op6_over_budget,
        op7_tiny_ok,
    ];
    let out = store.apply_remote_ops(&batch, 2000).unwrap();

    assert!(
        !dir.path().join("MEMORY.md").exists(),
        "secret remote Put must never be written to disk"
    );
    assert!(
        !dir.path()
            .join("episodic/2026-12-06/dev-remote.md")
            .exists(),
        "secret remote AppendEpisodic must never be written to disk"
    );
    assert!(
        !dir.path().join("USER.md").exists(),
        "oversize remote Put must never be written to disk"
    );
    assert!(
        !dir.path().join("projects/p2.md").exists(),
        "over-budget remote Put must never be written to disk"
    );
    assert_eq!(
        store
            .read_file("projects/healthy.md", false)
            .unwrap()
            .content,
        "# Healthy\n- healthy_canary_sync\n"
    );
    assert_eq!(
        store.read_file("projects/tiny.md", false).unwrap().content,
        "ok\n"
    );
    assert!(
        store
            .index
            .query_fts("\"secret_canary_put\"", 10)
            .unwrap()
            .is_empty(),
        "secret remote Put must never enter FTS5"
    );
    assert!(
        store
            .index
            .query_fts("\"secret_canary_ep\"", 10)
            .unwrap()
            .is_empty(),
        "secret remote AppendEpisodic must never enter FTS5"
    );
    assert_eq!(
        store.version_vector().unwrap().get("dev-remote"),
        7,
        "version vector must still advance past rejected ops so sync never wedges"
    );
    assert!(
        out.dropped_ops >= 4,
        "rejected ops should be counted in dropped_ops: {out:?}"
    );
    // Rejected secret ops must NOT be stored for third-party relay.
    let (relayed, _) = store
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();
    assert!(
        relayed
            .iter()
            .all(|op| !op.body.as_deref().unwrap_or("").contains(fake_secret)),
        "secret op must never be retained in sync_ops for relay"
    );

    // 7. Snapshot chunk with secret L1, secret conflict, secret episodic, oversize L1,
    //    over-budget page, and a healthy page: only the healthy page writes cleanly!
    let snap_dir = TempDir::new().unwrap();
    let snap_cfg = MemoryStoreConfig {
        l1_file_max_bytes: 256,
        page_max_bytes: 512,
        episodic_shard_max_bytes: 512,
        files_target_bytes: 512,
        files_hard_bytes: 600,
        ..Default::default()
    };
    let mut snap_store =
        MemoryStore::open_with_config(snap_dir.path(), "dev-snap", snap_cfg).unwrap();
    let snap_files = vec![
        MemorySnapshotFile {
            path: "MEMORY.md".to_owned(),
            hlc: MemoryHlc { ms: 3000, c: 0 },
            origin: "dev-remote".to_owned(),
            revision: "r1".to_owned(),
            content: format!("# Secret Snap\n- snap_secret_l1 {fake_secret}\n"),
        },
        MemorySnapshotFile {
            path: "conflicts/memory/3000-0-dev-remote.md".to_owned(),
            hlc: MemoryHlc { ms: 3001, c: 0 },
            origin: "dev-remote".to_owned(),
            revision: "r2".to_owned(),
            content: format!("# Secret Conflict\n- snap_secret_conflict {fake_secret}\n"),
        },
        MemorySnapshotFile {
            path: "episodic/2026-12-06/dev-remote.md".to_owned(),
            hlc: MemoryHlc { ms: 3002, c: 0 },
            origin: "dev-remote".to_owned(),
            revision: "r3".to_owned(),
            content: format!(
                "- [2026-12-06T10:00:00Z] (dev-remote/ep-snap-1) snap_secret_ep {fake_secret}\n"
            ),
        },
        MemorySnapshotFile {
            path: "USER.md".to_owned(),
            hlc: MemoryHlc { ms: 3003, c: 0 },
            origin: "dev-remote".to_owned(),
            revision: "r4".to_owned(),
            content: "u".repeat(400),
        },
        MemorySnapshotFile {
            path: "projects/snap_ok.md".to_owned(),
            hlc: MemoryHlc { ms: 3004, c: 0 },
            origin: "dev-remote".to_owned(),
            revision: "r5".to_owned(),
            content: "k".repeat(450),
        },
        MemorySnapshotFile {
            path: "projects/snap_over_budget.md".to_owned(),
            hlc: MemoryHlc { ms: 3005, c: 0 },
            origin: "dev-remote".to_owned(),
            revision: "r6".to_owned(),
            content: "m".repeat(450),
        },
    ];
    let snap_out = snap_store
        .apply_snapshot_chunk(
            &snap_files,
            &[],
            &MemoryVersionVector::default(),
            true,
            3100,
        )
        .unwrap();
    assert!(!snap_dir.path().join("MEMORY.md").exists());
    assert!(
        !snap_dir
            .path()
            .join("conflicts/memory/3000-0-dev-remote.md")
            .exists()
    );
    assert!(
        !snap_dir
            .path()
            .join("episodic/2026-12-06/dev-remote.md")
            .exists()
    );
    assert!(!snap_dir.path().join("USER.md").exists());
    assert!(
        !snap_dir
            .path()
            .join("projects/snap_over_budget.md")
            .exists()
    );
    assert_eq!(
        snap_out.written_paths,
        vec!["projects/snap_ok.md".to_owned()]
    );
    assert!(
        snap_store
            .index
            .query_fts("\"snap_secret_l1\"", 10)
            .unwrap()
            .is_empty()
    );

    // 8. Concurrent conflict loser sibling with secret MUST NOT be written as a conflict file
    //    (neither via apply_remote_ops ExistingWinsWithConflict nor via apply_snapshot_chunk).
    let conflict_dir = TempDir::new().unwrap();
    let mut cstore = MemoryStore::open(conflict_dir.path(), "dev-local").unwrap();
    cstore
        .write_file(make_edit(
            "projects/shared.md",
            "# Shared\n- local winner\n",
        ))
        .unwrap();
    let local_lww = cstore
        .sync_db
        .get_lww("projects/shared.md")
        .unwrap()
        .expect("local lww");
    // Craft an older-HLC concurrent remote Put carrying a secret -> ExistingWinsWithConflict.
    let secret_loser_op = MemorySyncOp {
        op_id: "op-loser-secret".to_owned(),
        origin: "dev-evil".to_owned(),
        seq: 1,
        hlc: MemoryHlc {
            ms: local_lww.hlc.ms.saturating_sub(100),
            c: 0,
        },
        path: "projects/shared.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: Some(sha256_hex(fake_secret.as_bytes())),
        body: Some(format!("# Conflict Leak\n- {fake_secret}\n")),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    let conflict_out = cstore.apply_remote_ops(&[secret_loser_op], 5000).unwrap();
    assert_eq!(conflict_out.conflicts_created, 0);
    assert_eq!(conflict_out.dropped_ops, 1);
    assert!(cstore.collect_conflicts_by_slug().unwrap().is_empty());

    // Same for snapshot ExistingWinsWithConflict with secret.
    let snap_loser = MemorySnapshotFile {
        path: "projects/shared.md".to_owned(),
        hlc: MemoryHlc {
            ms: local_lww.hlc.ms.saturating_sub(50),
            c: 0,
        },
        origin: "dev-evil".to_owned(),
        revision: "r-evil".to_owned(),
        content: format!("# Snap Conflict Leak\n- {fake_secret}\n"),
    };
    let snap_conflict_out = cstore
        .apply_snapshot_chunk(
            &[snap_loser],
            &[],
            &MemoryVersionVector::default(),
            true,
            5100,
        )
        .unwrap();
    assert_eq!(snap_conflict_out.conflicts_created, 0);
    assert!(cstore.collect_conflicts_by_slug().unwrap().is_empty());
}

#[test]
fn edit_batch_preflight_checks_peak_growth_and_aliases_without_publication() {
    let dir = TempDir::new().unwrap();
    let store = MemoryStore::open_with_config(
        dir.path(),
        "home",
        MemoryStoreConfig {
            files_hard_bytes: 12,
            ..Default::default()
        },
    )
    .unwrap();
    let opts = WriteV2Options::default();
    let edits = [
        make_edit("projects/alpha.md", "1234567"),
        make_edit("concepts/tools.md", "7654321"),
    ];
    let before = store.version_vector().unwrap();
    for edit in &edits {
        store.preflight_edits(std::iter::once(edit), &opts).unwrap();
    }
    assert!(matches!(
        store.preflight_edits(edits.iter(), &opts),
        Err(MemoryError::BudgetExceeded { .. })
    ));
    let aliases = [
        make_edit("projects/alpha.md", "one"),
        make_edit("projects/Alpha.md", "two"),
    ];
    assert!(matches!(
        store.preflight_edits(aliases.iter(), &opts),
        Err(MemoryError::InvalidPath { .. })
    ));
    assert_eq!(store.version_vector().unwrap(), before);
    assert!(!dir.path().join("projects/alpha.md").exists());
}
