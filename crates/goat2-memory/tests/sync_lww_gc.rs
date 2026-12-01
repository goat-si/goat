use goat2_contracts::limits::MEMORY_SYNC_JOURNAL_HARD_BYTES;
use goat2_contracts::{
    MemoryHlc, MemoryOpKind, MemorySyncOp, MemorySyncPeerState, MemoryVersionVector,
};
use goat2_memory::hlc::HlcClock;
use goat2_memory::{EditRequest, ForgetRequest, MemoryStore, MemoryStoreConfig};
use tempfile::TempDir;

fn edit(path: &str, content: &str) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "tester".to_owned(),
        source: None,
    }
}

#[test]
fn hlc_monotonicity_and_observe() {
    let mut clock = HlcClock::default();
    let t1 = clock.tick(1000);
    let t2 = clock.tick(1000);
    let t3 = clock.tick(900); // wall clock went backwards
    assert!(t1 < t2);
    assert!(t2 < t3);
    assert_eq!(t3.ms, 1000);
    assert_eq!(t3.c, 2);

    let remote = MemoryHlc { ms: 5000, c: 7 };
    let t4 = clock.observe(&remote, 1005);
    assert_eq!(t4.ms, 5000);
    assert_eq!(t4.c, 8);
}

#[test]
fn three_device_out_of_order_lww_convergence() {
    let op_a = MemorySyncOp {
        op_id: "dev-a:1".to_owned(),
        origin: "dev-a".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 1000, c: 0 },
        path: "concepts/shared.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some("From device A\n".to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    let op_b = MemorySyncOp {
        op_id: "dev-b:1".to_owned(),
        origin: "dev-b".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 1000, c: 1 },
        path: "concepts/shared.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some("From device B\n".to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    let op_c = MemorySyncOp {
        op_id: "dev-c:1".to_owned(),
        origin: "dev-c".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 1000, c: 2 },
        path: "concepts/shared.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some("From device C\n".to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };

    // Deliver one op at a time in ALL 6 permutations and assert bit-for-bit convergence!
    let perms = [
        [&op_a, &op_b, &op_c],
        [&op_a, &op_c, &op_b],
        [&op_b, &op_a, &op_c],
        [&op_b, &op_c, &op_a],
        [&op_c, &op_a, &op_b],
        [&op_c, &op_b, &op_a],
    ];

    for (idx, order) in perms.iter().enumerate() {
        let dir = TempDir::new().unwrap();
        let mut store = MemoryStore::open(dir.path(), format!("dev-r{idx}")).unwrap();
        for op in order {
            store.apply_remote_ops(&[(*op).clone()], 2000).unwrap();
        }
        let doc = store.read_file("concepts/shared.md", false).unwrap();
        assert_eq!(
            doc.content, "From device C\n",
            "perm {idx} canonical mismatch"
        );
        assert_eq!(
            doc.conflicts,
            vec![
                "conflicts/concepts__shared.md/1000-0-dev-a.md".to_owned(),
                "conflicts/concepts__shared.md/1000-1-dev-b.md".to_owned(),
            ],
            "perm {idx} conflict list mismatch"
        );
        assert_eq!(
            store
                .read_file("conflicts/concepts__shared.md/1000-0-dev-a.md", false)
                .unwrap()
                .content,
            "From device A\n"
        );
        assert_eq!(
            store
                .read_file("conflicts/concepts__shared.md/1000-1-dev-b.md", false)
                .unwrap()
                .content,
            "From device B\n"
        );
    }
}

#[test]
fn forget_commutes_with_put_in_both_orders() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut dev_a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut dev_b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

    dev_a
        .write_file(edit("concepts/ephemeral.md", "Keep this secret note\n"))
        .unwrap();
    let (ops_a, _) = dev_a
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();

    dev_b
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some("Keep this secret note".to_owned()),
            source_id: None,
            path: None,
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    let (ops_b, _) = dev_b
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();

    // Order 1: Put then Forget
    let dir_c1 = TempDir::new().unwrap();
    let mut c1 = MemoryStore::open(dir_c1.path(), "dev-c1").unwrap();
    c1.apply_remote_ops(&ops_a, 5000).unwrap();
    c1.apply_remote_ops(&ops_b, 5001).unwrap();
    assert!(c1.read_file("concepts/ephemeral.md", false).is_err());

    // Order 2: Forget then Put
    let dir_c2 = TempDir::new().unwrap();
    let mut c2 = MemoryStore::open(dir_c2.path(), "dev-c2").unwrap();
    c2.apply_remote_ops(&ops_b, 5000).unwrap();
    c2.apply_remote_ops(&ops_a, 5001).unwrap();
    assert!(c2.read_file("concepts/ephemeral.md", false).is_err());
}

#[test]
fn store_and_forward_relay_and_immediate_post_ack_gc() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_c = TempDir::new().unwrap();
    let mut dev_a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut dev_b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
    let mut dev_c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

    // A writes a note
    dev_a
        .write_file(edit("concepts/relay.md", "Relayed via B\n"))
        .unwrap();

    // A -> B
    let (ops_ab, _) = dev_a
        .ops_since(&dev_b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert_eq!(ops_ab.len(), 1);
    dev_b.apply_remote_ops(&ops_ab, 10_000).unwrap();
    let gc_a = dev_a
        .record_peer_ack(
            "dev-b",
            None,
            Some("B"),
            &dev_b.version_vector().unwrap(),
            10_001,
        )
        .unwrap();
    assert_eq!(gc_a.ack_deleted_ops, 1);

    // Verify 0 retained ACKed ops on A immediately after ACK!
    let status_a = dev_a.status_snapshot(true, true).unwrap();
    assert_eq!(status_a.sync.journal_ops, 0);

    // B relays A's third-party op to C (A is never connected to C!)
    let (ops_bc, _) = dev_b
        .ops_since(&dev_c.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    assert_eq!(ops_bc.len(), 1);
    assert_eq!(ops_bc[0].origin, "dev-a");
    dev_c.apply_remote_ops(&ops_bc, 10_002).unwrap();
    assert_eq!(
        dev_c.read_file("concepts/relay.md", false).unwrap().content,
        "Relayed via B\n"
    );
}

#[test]
fn inbox_out_of_order_buffering_caps_and_ttl() {
    let dir = TempDir::new().unwrap();
    let mut cfg = MemoryStoreConfig::default();
    cfg.sync_limits.inbox_max_per_origin = 2;
    cfg.sync_limits.inbox_ttl_secs = 60;
    let mut store = MemoryStore::open_with_config(dir.path(), "dev-a", cfg).unwrap();

    let make_op = |seq: u64| MemorySyncOp {
        op_id: format!("dev-b:{seq}"),
        origin: "dev-b".to_owned(),
        seq,
        hlc: MemoryHlc {
            ms: 1000 + seq,
            c: 0,
        },
        path: "concepts/seq.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some(format!("seq {seq}\n")),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };

    // seq 2 and 3 arrive before seq 1 -> buffered
    let o1 = store
        .apply_remote_ops(&[make_op(2), make_op(3)], 10_000)
        .unwrap();
    assert_eq!(o1.buffered_ops, 2);
    assert_eq!(o1.applied_ops, 0);

    // seq 4 exceeds per-origin cap (2) -> dropped and sets snapshot_needed
    let o2 = store.apply_remote_ops(&[make_op(4)], 10_001).unwrap();
    assert_eq!(o2.dropped_ops, 1);
    assert!(o2.snapshot_needed);

    // seq 1 arrives -> applies 1 and drains buffered 2 & 3 in order!
    let o3 = store.apply_remote_ops(&[make_op(1)], 10_002).unwrap();
    assert_eq!(o3.applied_ops, 3);
    assert_eq!(
        store.read_file("concepts/seq.md", false).unwrap().content,
        "seq 3\n"
    );

    // Buffer a future op and verify TTL expiry prunes it on compact
    let o4 = store.apply_remote_ops(&[make_op(99)], 20_000).unwrap();
    assert_eq!(o4.buffered_ops, 1);
    let compact = store.gc_and_compact(20_000 + 120_000).unwrap();
    assert_eq!(compact.inbox_pruned_ops, 1);
}

#[test]
fn journal_hard_cap_40mib_offline_peer_never_blocks_and_recovers_via_snapshot() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut dev_a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut dev_b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

    // Register peer B as recently seen (live) with empty ACK vector (offline peer)
    let now = goat2_memory::io::now_ms();
    dev_a
        .upsert_peer_status(
            "dev-b",
            Some("node-b"),
            Some("Offline Peer"),
            MemorySyncPeerState::Idle,
            now,
            None,
        )
        .unwrap();

    // Write ~40 MiB of sync ops (700 writes of 60 KiB each = ~42 MiB) overwriting a single file
    // so file budget stays 60 KiB while sync journal crosses the 32 MiB hard cap!
    let payload_pad = "z".repeat(60 * 1024);
    for i in 0..700u32 {
        let body = format!("revision-{i:04}\n{payload_pad}");
        dev_a.write_file(edit("concepts/heavy.md", &body)).unwrap();
    }

    // Writes NEVER blocked, journal stayed strictly <= 32 MiB hard cap, and snapshot_needed == true!
    let status = dev_a.status_snapshot(true, true).unwrap();
    assert!(
        status.sync.journal_bytes <= MEMORY_SYNC_JOURNAL_HARD_BYTES,
        "journal_bytes {} exceeded 32 MiB hard cap {}",
        status.sync.journal_bytes,
        MEMORY_SYNC_JOURNAL_HARD_BYTES
    );
    assert!(dev_a.snapshot_needed().unwrap());
    assert!(
        dev_b
            .version_vector()
            .unwrap()
            .is_behind(&dev_a.floor_vector().unwrap()),
        "offline peer B must be behind A's evicted floor vector"
    );

    // Recover peer B via snapshot chunks and assert 100% convergence!
    let chunks = dev_a.build_snapshot(256 * 1024).unwrap();
    assert!(!chunks.is_empty());
    let mut all_files = Vec::new();
    let mut all_forgotten = Vec::new();
    let mut snap_vec = MemoryVersionVector::default();
    for ch in chunks {
        all_files.extend(ch.files);
        all_forgotten.extend(ch.forgotten_lines);
        snap_vec.merge(&ch.vector);
    }
    dev_b
        .apply_snapshot(&all_files, &all_forgotten, &snap_vec, now + 1000)
        .unwrap();

    assert_eq!(
        dev_b.read_file("concepts/heavy.md", false).unwrap().content,
        dev_a.read_file("concepts/heavy.md", false).unwrap().content
    );
    assert_eq!(dev_b.version_vector().unwrap().get("dev-a"), 700);
}

#[test]
fn sequential_edits_across_devices_produce_zero_conflicts() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_c = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
    let mut c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

    // A writes v1, syncs to B and C.
    a.write_file(edit("concepts/doc.md", "Version 1 from A\n"))
        .unwrap();
    let (ops_a1, _) = a
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&ops_a1, 1000).unwrap();
    c.apply_remote_ops(&ops_a1, 1000).unwrap();

    // B sequentially edits v1 -> v2 (carrying base_hlc/base_origin of A's v1), syncs to A and C.
    b.write_file(edit("concepts/doc.md", "Version 2 from B\n"))
        .unwrap();
    let (ops_b, _) = b
        .ops_since(&a.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    let out_a = a.apply_remote_ops(&ops_b, 2000).unwrap();
    let out_c = c.apply_remote_ops(&ops_b, 2000).unwrap();

    assert_eq!(
        out_a.conflicts_created, 0,
        "sequential edit must not conflict on A"
    );
    assert_eq!(
        out_c.conflicts_created, 0,
        "sequential edit must not conflict on C"
    );
    for (name, store) in [("A", &a), ("B", &b), ("C", &c)] {
        let doc = store.read_file("concepts/doc.md", false).unwrap();
        assert_eq!(doc.content, "Version 2 from B\n", "{name}");
        assert!(
            doc.conflicts.is_empty(),
            "{name} must have zero conflicts: {:?}",
            doc.conflicts
        );
    }
}

#[test]
fn interrupted_multi_chunk_snapshot_does_not_advance_vector_before_final_chunk() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

    a.write_file(edit("concepts/c1.md", &"1".repeat(48 * 1024)))
        .unwrap();
    a.write_file(edit("concepts/c2.md", &"2".repeat(48 * 1024)))
        .unwrap();
    let chunks = a.build_snapshot(64 * 1024).unwrap();
    assert!(
        chunks.len() >= 2,
        "expected multi-chunk snapshot, got {}",
        chunks.len()
    );

    // Apply ONLY chunk 0 (non-final -> connection drops before chunk 1!).
    b.apply_snapshot_chunk(
        &chunks[0].files,
        &chunks[0].forgotten_lines,
        &chunks[0].vector,
        false,
        5000,
    )
    .unwrap();
    // Version vector MUST NOT advance yet so chunk 1 is never silently lost!
    assert_eq!(
        b.version_vector().unwrap().get("dev-a"),
        0,
        "non-final snapshot chunk must not commit version vector"
    );

    // Apply remaining chunks with is_final=true on the last chunk.
    for (idx, ch) in chunks.iter().enumerate().skip(1) {
        let is_final = idx + 1 == chunks.len();
        b.apply_snapshot_chunk(&ch.files, &ch.forgotten_lines, &ch.vector, is_final, 5001)
            .unwrap();
    }
    assert_eq!(b.version_vector().unwrap().get("dev-a"), 2);
    assert!(b.read_file("concepts/c1.md", false).is_ok());
    assert!(b.read_file("concepts/c2.md", false).is_ok());
}

#[test]
fn path_only_forget_syncs_and_allows_later_writes_and_snapshots_while_blocking_stale_puts() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_c = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
    let mut c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

    // 1. A writes MEMORY.md and syncs it to B.
    a.write_file(edit("MEMORY.md", "# Memory\n\n- Old entry to forget.\n"))
        .unwrap();
    let (ops_1, _) = a
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&ops_1, 1000).unwrap();
    assert!(b.read_file("MEMORY.md", false).is_ok());

    // Capture a stale pre-forget Put from an offline device D with an older HLC.
    let stale_pre_forget_op = MemorySyncOp {
        op_id: "dev-d:1".to_owned(),
        origin: "dev-d".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 1, c: 0 },
        path: "MEMORY.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some("# Memory\n\n- Stale pre-forget edit.\n".to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };

    // 2. A performs path-only forget of MEMORY.md; syncs to B -> B's copy is purged.
    a.forget(ForgetRequest {
        path: Some("MEMORY.md".to_owned()),
        actor: "user".to_owned(),
        ..Default::default()
    })
    .unwrap();
    let (ops_2, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&ops_2, 2000).unwrap();
    assert!(b.read_file("MEMORY.md", false).is_err());

    // 3. Stale pre-forget Put arriving on B after the forget MUST be ignored (no resurrection!).
    b.apply_remote_ops(&[stale_pre_forget_op], 2001).unwrap();
    assert!(
        b.read_file("MEMORY.md", false).is_err(),
        "stale pre-forget Put must not resurrect MEMORY.md after path-only forget"
    );

    // 4. A writes brand-new content to MEMORY.md and syncs to B -> B converges cleanly!
    a.write_file(edit("MEMORY.md", "# Memory\n\n- Fresh post-forget v1.\n"))
        .unwrap();
    let (ops_3, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&ops_3, 3000).unwrap();
    assert_eq!(
        b.read_file("MEMORY.md", false).unwrap().content,
        "# Memory\n\n- Fresh post-forget v1.\n"
    );

    // 5. B edits MEMORY.md and syncs back to A -> A and B converge with zero conflicts!
    b.write_file(edit(
        "MEMORY.md",
        "# Memory\n\n- Fresh post-forget v2 from B.\n",
    ))
    .unwrap();
    let (ops_4, _) = b
        .ops_since(&a.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    let out_a = a.apply_remote_ops(&ops_4, 4000).unwrap();
    assert_eq!(out_a.conflicts_created, 0);
    assert_eq!(
        a.read_file("MEMORY.md", false).unwrap().content,
        "# Memory\n\n- Fresh post-forget v2 from B.\n"
    );

    // 6. Snapshot from A to brand-new device C delivers fresh MEMORY.md cleanly!
    let chunks = a.build_snapshot(256 * 1024).unwrap();
    for (idx, ch) in chunks.iter().enumerate() {
        c.apply_snapshot_chunk(
            &ch.files,
            &ch.forgotten_lines,
            &ch.vector,
            idx + 1 == chunks.len(),
            5000,
        )
        .unwrap();
    }
    assert_eq!(
        c.read_file("MEMORY.md", false).unwrap().content,
        "# Memory\n\n- Fresh post-forget v2 from B.\n"
    );
}

#[test]
fn remote_forget_commutes_with_newer_write_and_never_touches_local_threads() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
    let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

    // Local-only private thread scratchpad on B contains a phrase that A will forget remotely.
    b.write_file(edit(
        "threads/local-thr-1.md",
        "# Thread 1\n\n- Private local note mentioning secret-phrase-42.\n",
    ))
    .unwrap();

    // A writes MEMORY.md and forgets it at an earlier HLC, then B writes a strictly newer distinct MEMORY.md.
    a.write_file(edit(
        "MEMORY.md",
        "# Memory\n\n- Old line secret-phrase-42.\n",
    ))
    .unwrap();
    let (ops_init, _) = a
        .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&ops_init, 1000).unwrap();

    // A forgets both by sentence (to test remote thread isolation) and by path (to test commutation).
    a.forget(ForgetRequest {
        sentence: Some("secret-phrase-42".to_owned()),
        actor: "user".to_owned(),
        ..Default::default()
    })
    .unwrap();
    a.write_file(edit("concepts/commute.md", "# Commute\n\n- Old v1.\n"))
        .unwrap();
    let (ops_c1, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();
    b.apply_remote_ops(&ops_c1, 2000).unwrap();

    // Verify B's local private `threads/local-thr-1.md` was NOT modified by A's remote sentence forget!
    assert_eq!(
        b.read_file("threads/local-thr-1.md", false)
            .unwrap()
            .content,
        "# Thread 1\n\n- Private local note mentioning secret-phrase-42.\n"
    );

    // Now test Forget/Put commutation: A forgets `concepts/commute.md` BEFORE B writes a strictly
    // newer version, and each device receives the other's op in opposite order.
    a.forget(ForgetRequest {
        path: Some("concepts/commute.md".to_owned()),
        actor: "user".to_owned(),
        ..Default::default()
    })
    .unwrap();
    let (ops_a_forget, _) = a
        .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();

    // Ensure B's HLC is strictly newer than A's forget op.
    let newer_ts = ops_a_forget
        .iter()
        .map(|o| o.hlc.ms)
        .max()
        .unwrap_or(0)
        .saturating_add(500);
    std::thread::sleep(std::time::Duration::from_millis(2));
    b.write_file(edit(
        "concepts/commute.md",
        "# Commute\n\n- Strictly newer write from B.\n",
    ))
    .unwrap();
    let (ops_b_put, _) = b
        .ops_since(&a.version_vector().unwrap(), 100, 1024 * 1024)
        .unwrap();

    // Cross-deliver in opposite orders: A gets B's Put after A's Forget; B gets A's Forget after B's Put.
    a.apply_remote_ops(&ops_b_put, newer_ts).unwrap();
    b.apply_remote_ops(&ops_a_forget, newer_ts).unwrap();

    let a_doc = a.read_file("concepts/commute.md", false).unwrap().content;
    let b_doc = b.read_file("concepts/commute.md", false).unwrap().content;
    assert_eq!(a_doc, "# Commute\n\n- Strictly newer write from B.\n");
    assert_eq!(b_doc, "# Commute\n\n- Strictly newer write from B.\n");
}
