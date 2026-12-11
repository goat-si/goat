use super::*;
use goat2_contracts::MemoryFileKind;
use goat2_contracts::MemoryMatchKind;
use goat2_memory::paths::sanitize_slug;
use serde_json::json;

fn sample_hit(path: &str, excerpt: &str, revision: &str) -> MemorySearchHit {
    MemorySearchHit {
        external_source: None,
        path: path.to_owned(),
        kind: MemoryFileKind::Project,
        line: 10,
        end_line: 12,
        excerpt: excerpt.to_owned(),
        match_kind: MemoryMatchKind::Fts,
        score: 1200,
        revision: revision.to_owned(),
        updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
    }
}

fn sample_doc(path: &str, content: &str, revision: &str) -> MemoryFileDocument {
    MemoryFileDocument {
        path: path.to_owned(),
        kind: MemoryFileKind::L1,
        content: content.to_owned(),
        revision: revision.to_owned(),
        bytes: content.len() as u64,
        updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
        synced: true,
        virtual_merged: false,
        history: None,
        conflicts: Vec::new(),
    }
}

#[test]
fn records_all_five_entry_kinds_and_deduplicates_id_lists() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-all-kinds");
    store.begin_turn(&tid, "turn-1");

    store.record_provided(
        &tid,
        None,
        &["MEMORY.md".to_owned(), "USER.md".to_owned()],
        Some("Injected baseline memory"),
    );

    store.record_search(
        &tid,
        None,
        "deploy pipeline",
        Some("project"),
        &[
            sample_hit(
                "projects/alpha.md",
                "Deploy via blue-green rollout",
                "rev-1",
            ),
            sample_hit("projects/alpha.md", "Second hit in same file", "rev-1"),
        ],
        false,
    );

    let doc = sample_doc(
        "MEMORY.md",
        "# Memory\nKeep releases deterministic.",
        "rev-2",
    );
    store.record_read(&tid, None, &doc);

    store.record_write(
        &tid,
        None,
        Some("mem_42"),
        "projects/alpha.md",
        Some("project"),
        "rev-3",
        Some("Saved rollout preference"),
    );

    let forget_res = MemoryForgetResult {
        external_untouched: Vec::new(),
        tombstone_id: "tomb_99".to_owned(),
        removed_files: vec!["concepts/old.md".to_owned()],
        updated_files: Vec::new(),
        scrubbed_history_entries: 1,
        purged_ops: 0,
        removed_conflicts: 0,
        noop: false,
    };
    store.record_forget(&tid, None, &forget_res);

    let receipt = store
        .receipt_for_turn(&tid, "turn-1")
        .expect("receipt recorded");
    // Two hits in projects/alpha.md are one recalled memory.
    assert_eq!(receipt.entries.len(), 6);
    assert_eq!(
        receipt.entries.iter().map(|e| e.kind).collect::<Vec<_>>(),
        vec![
            TurnMemoryEntryKind::Provided,
            TurnMemoryEntryKind::Provided,
            TurnMemoryEntryKind::Recalled,
            TurnMemoryEntryKind::Read,
            TurnMemoryEntryKind::Write,
            TurnMemoryEntryKind::Forgotten,
        ]
    );
    assert_eq!(
        receipt.recalled_ids,
        vec![
            "MEMORY.md".to_owned(),
            "USER.md".to_owned(),
            "projects/alpha.md".to_owned()
        ]
    );
    assert_eq!(
        receipt.written_ids,
        vec!["mem_42".to_owned(), "tomb_99".to_owned()]
    );
    assert!(!receipt.truncated);
    assert!(!receipt.incomplete);
}

#[test]
fn enforces_entry_cap_and_utf8_cjk_excerpt_truncation() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-cap");
    let long_cjk = "가나다라마바사아자차카타파하東京サーバー数据库配置".repeat(20);
    assert!(long_cjk.chars().count() > MAX_RECEIPT_EXCERPT_CHARS);

    for i in 0..(MAX_RECEIPT_ENTRIES_PER_TURN + 10) {
        store.record_write(
            &tid,
            Some("turn-cap"),
            Some(&format!("mem_{i}")),
            "projects/cap.md",
            Some("project"),
            "rev-cap",
            Some(&long_cjk),
        );
    }

    let receipt = store
        .receipt_for_turn(&tid, "turn-cap")
        .expect("capped receipt");
    assert_eq!(receipt.entries.len(), MAX_RECEIPT_ENTRIES_PER_TURN);
    assert!(receipt.truncated);

    let excerpt = receipt.entries[0]
        .excerpt
        .as_deref()
        .expect("excerpt present");
    assert!(excerpt.chars().count() <= MAX_RECEIPT_EXCERPT_CHARS);
    assert!(excerpt.ends_with('…'));
    assert!(excerpt.starts_with("가나다"));
}

#[test]
fn enforces_strict_per_thread_isolation() {
    let store = TurnMemoryReceiptStore::new();
    let thread_a = ThreadId::new("thread-a");
    let thread_b = ThreadId::new("thread-b");

    store.record_write(
        &thread_a,
        Some("turn-shared-id"),
        Some("secret_a"),
        "threads/a.md",
        Some("thread"),
        "rev-a",
        Some("Only visible to thread A"),
    );
    store.record_write(
        &thread_b,
        Some("turn-shared-id"),
        Some("secret_b"),
        "threads/b.md",
        Some("thread"),
        "rev-b",
        Some("Only visible to thread B"),
    );

    let receipt_a = store
        .receipt_for_turn(&thread_a, "turn-shared-id")
        .expect("thread A receipt");
    let receipt_b = store
        .receipt_for_turn(&thread_b, "turn-shared-id")
        .expect("thread B receipt");

    assert_eq!(receipt_a.thread_id, "thread-a");
    assert_eq!(receipt_a.written_ids, vec!["secret_a".to_owned()]);
    assert_eq!(receipt_b.thread_id, "thread-b");
    assert_eq!(receipt_b.written_ids, vec!["secret_b".to_owned()]);

    store.clear_thread(&thread_a);
    assert!(store.receipts_for_thread(&thread_a).is_empty());
    assert_eq!(store.receipts_for_thread(&thread_b).len(), 1);
}

#[test]
fn tracks_active_turn_lifecycle_and_default_fallback() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-lifecycle");

    assert_eq!(store.active_turn(&tid), None);
    store.begin_turn(&tid, "turn-active");
    assert_eq!(store.active_turn(&tid).as_deref(), Some("turn-active"));

    store.record_for_active_or_default(
        &tid,
        TurnMemoryReceiptEntry {
            id: String::new(),
            kind: TurnMemoryEntryKind::Read,
            memory_id: None,
            path: Some("USER.md".to_owned()),
            scope: Some("l1".to_owned()),
            source: Some("USER.md".to_owned()),
            query: None,
            excerpt: Some("Read user profile".to_owned()),
            revision_id: Some("rev-u1".to_owned()),
            recorded_at: String::new(),
        },
    );
    store.mark_incomplete(&tid, None);
    store.end_turn(&tid);
    assert_eq!(store.active_turn(&tid), None);

    let active_receipt = store
        .receipt_for_turn(&tid, "turn-active")
        .expect("active turn receipt");
    assert!(active_receipt.incomplete);
    assert_eq!(active_receipt.recalled_ids, vec!["USER.md".to_owned()]);

    store.record_for_active_or_default(
        &tid,
        TurnMemoryReceiptEntry {
            id: String::new(),
            kind: TurnMemoryEntryKind::Write,
            memory_id: Some("mem_default".to_owned()),
            path: Some("MEMORY.md".to_owned()),
            scope: Some("user".to_owned()),
            source: Some("MEMORY.md".to_owned()),
            query: None,
            excerpt: Some("Fallback default turn".to_owned()),
            revision_id: Some("rev-d1".to_owned()),
            recorded_at: String::new(),
        },
    );

    let default_receipt = store
        .receipt_for_turn(&tid, DEFAULT_TURN_ID)
        .expect("default turn receipt");
    assert_eq!(default_receipt.written_ids, vec!["mem_default".to_owned()]);
    assert_eq!(
        store.latest_receipt(&tid).map(|r| r.turn_id),
        Some(DEFAULT_TURN_ID.to_owned())
    );
}

#[test]
fn serializes_ui_envelope_with_expected_camel_case_fields() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-ui");
    store.record_search(
        &tid,
        Some("turn-ui"),
        "release checklist",
        Some("project"),
        &[sample_hit(
            "projects/release.md",
            "Run integration checks before shipping",
            "sha256:abc",
        )],
        true,
    );

    let receipt = store.receipt_for_turn(&tid, "turn-ui").expect("ui receipt");
    let envelope = to_turn_memory_envelope(&receipt);
    let tm = envelope
        .get("turnMemory")
        .and_then(Value::as_object)
        .expect("turnMemory object");

    assert_eq!(
        tm.get("threadId").and_then(Value::as_str),
        Some("thread-ui")
    );
    assert_eq!(tm.get("turnId").and_then(Value::as_str), Some("turn-ui"));
    assert_eq!(tm.get("truncated").and_then(Value::as_bool), Some(false));
    assert_eq!(tm.get("incomplete").and_then(Value::as_bool), Some(true));
    assert!(tm.get("recalledIds").and_then(Value::as_array).is_some());
    assert!(tm.get("writtenIds").and_then(Value::as_array).is_some());
    assert!(tm.get("updatedAt").and_then(Value::as_str).is_some());

    let first = tm
        .get("entries")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
        .expect("first entry");
    assert_eq!(first.get("kind").and_then(Value::as_str), Some("recalled"));
    assert_eq!(
        first.get("query").and_then(Value::as_str),
        Some("release checklist")
    );
    assert_eq!(first.get("scope").and_then(Value::as_str), Some("project"));
    assert_eq!(
        first.get("source").and_then(Value::as_str),
        Some("projects/release.md")
    );
    assert_eq!(
        first.get("revisionId").and_then(Value::as_str),
        Some("sha256:abc")
    );
    assert_eq!(
        first.get("excerpt").and_then(Value::as_str),
        Some("Run integration checks before shipping")
    );
    assert!(first.get("recordedAt").and_then(Value::as_str).is_some());
}

#[test]
fn persists_and_reloads_thread_receipts_atomically() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tid = ThreadId::new("thread/persist:1");
    let store = TurnMemoryReceiptStore::new();

    store.record_provided(
        &tid,
        Some("turn-1"),
        &["MEMORY.md".to_owned()],
        Some("Baseline context"),
    );
    store.record_write(
        &tid,
        Some("turn-2"),
        Some("mem_persist"),
        "projects/demo.md",
        Some("project"),
        "rev-p1",
        Some("Persisted fact"),
    );

    store
        .save_thread_receipts(dir.path(), &tid)
        .expect("save receipts");

    let expected_file = dir
        .path()
        .join(RECEIPTS_DIR)
        .join(format!("{}.json", sanitize_slug(tid.as_str())));
    assert!(expected_file.is_file());

    let fresh = TurnMemoryReceiptStore::new();
    let loaded = fresh
        .load_thread_receipts(dir.path(), &tid)
        .expect("load receipts");
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].turn_id, "turn-1");
    assert_eq!(loaded[1].turn_id, "turn-2");
    assert_eq!(
        fresh
            .receipt_for_turn(&tid, "turn-2")
            .map(|r| r.written_ids),
        Some(vec!["mem_persist".to_owned()])
    );

    let missing = fresh
        .load_thread_receipts(dir.path(), &ThreadId::new("thread-never-saved"))
        .expect("missing file returns empty");
    assert!(missing.is_empty());
}

#[test]
fn record_recalled_items_captures_chunk_ids_scope_and_paths() {
    let tid = ThreadId::new("thread-recalled-items");
    let store = TurnMemoryReceiptStore::new();
    let items = vec![
        RecalledReceiptItem {
            memory_id: Some("01JE9PAGE:abcdef0123456789".to_owned()),
            path: "projects/goat2.md#L12".to_owned(),
            scope: "shared".to_owned(),
            excerpt: "Pen 2 memory sync mounts on /mesh/memory.".to_owned(),
            revision_id: Some("sha256:rev1".to_owned()),
        },
        RecalledReceiptItem {
            memory_id: Some("bots/ops/MEMORY.md:1122334455667788".to_owned()),
            path: "bots/ops/MEMORY.md#L4".to_owned(),
            scope: "bot:ops".to_owned(),
            excerpt: "Run canary check before Seoul deploy.".to_owned(),
            revision_id: None,
        },
    ];

    store.record_recalled_items(&tid, Some("run-r1"), "Seoul deploy", &items, false);
    let receipt = store
        .receipt_for_turn(&tid, "run-r1")
        .expect("recalled receipt exists");
    assert_eq!(receipt.entries.len(), 2);
    assert_eq!(receipt.entries[0].kind, TurnMemoryEntryKind::Recalled);
    assert_eq!(receipt.entries[0].scope.as_deref(), Some("shared"));
    assert_eq!(
        receipt.entries[0].path.as_deref(),
        Some("projects/goat2.md#L12")
    );
    assert_eq!(receipt.entries[1].scope.as_deref(), Some("bot:ops"));
    assert_eq!(
        receipt.recalled_ids,
        vec![
            "01JE9PAGE:abcdef0123456789".to_owned(),
            "bots/ops/MEMORY.md:1122334455667788".to_owned()
        ]
    );
}

#[test]
fn lazy_loads_persisted_receipts_preserves_history_across_restarts_and_exposes_envelopes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tid = ThreadId::new("thread-restart-lazy");

    let first = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    first.begin_turn(&tid, "turn-1");
    first.record_write(
        &tid,
        None,
        Some("mem-r1"),
        "projects/demo.md",
        Some("project"),
        "rev-1",
        Some("First persisted turn fact"),
    );
    first.end_turn(&tid);
    first
        .save_thread_receipts(dir.path(), &tid)
        .expect("persist turn-1");

    // Simulate a cold host restart with a brand-new receipt store pointed at the same root.
    let restarted = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let env = restarted
        .latest_turn_memory_envelope(&tid)
        .expect("lazy-loaded latest envelope");
    assert_eq!(env["turnMemory"]["turnId"], "turn-1");
    assert_eq!(env["turnMemory"]["writtenIds"], json!(["mem-r1"]));

    // Recording a second turn after restart preserves turn-1 rather than clobbering it.
    restarted.begin_turn(&tid, "turn-2");
    restarted.record_provided(&tid, None, &["USER.md".to_owned()], Some("L1 context"));
    restarted.end_turn(&tid);
    restarted
        .save_thread_receipts(dir.path(), &tid)
        .expect("persist turn-2");

    let envelopes = restarted.turn_memory_envelopes_for_thread(&tid);
    assert_eq!(envelopes.len(), 2);
    assert_eq!(envelopes[0]["turnMemory"]["turnId"], "turn-1");
    assert_eq!(envelopes[1]["turnMemory"]["turnId"], "turn-2");

    // Scrubbing forgotten memory persists the scrubbed state across restarts too.
    let third = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    third.scrub_forgotten(&tid, Some("mem-r1"), &[], &[]);
    let fourth = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let t1 = fourth
        .receipt_for_turn(&tid, "turn-1")
        .expect("turn-1 still present after scrub");
    assert!(t1.entries.iter().all(|e| e.excerpt.is_none()));

    // Clearing removes both RAM and persisted receipt file.
    fourth.clear_thread(&tid);
    let fifth = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    assert!(fifth.receipts_for_thread(&tid).is_empty());
}

fn recalled_or_provided(receipt: &TurnMemoryReceipt) -> Vec<&TurnMemoryReceiptEntry> {
    receipt
        .entries
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                TurnMemoryEntryKind::Recalled | TurnMemoryEntryKind::Provided
            )
        })
        .collect()
}

/// A turn that ran `memory.search` 5 times (10 hits each, overlapping files) on top of the
/// provided L1 context and automatic recall must show one entry per memory file, not one per hit.
#[test]
fn repeated_searches_and_recall_collapse_to_unique_memories() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-recall-dedup");
    store.begin_turn(&tid, "turn-dedup");

    store.record_provided(
        &tid,
        None,
        &["MEMORY.md".to_owned(), "USER.md".to_owned()],
        Some("Injected baseline memory"),
    );
    store.record_recalled_items(
        &tid,
        None,
        "deploy",
        &[
            RecalledReceiptItem {
                memory_id: Some("projects/p0.md:aaaa".to_owned()),
                path: "projects/p0.md#L3".to_owned(),
                scope: "shared".to_owned(),
                excerpt: "p0 chunk".to_owned(),
                revision_id: None,
            },
            RecalledReceiptItem {
                memory_id: Some("MEMORY.md:bbbb".to_owned()),
                path: "MEMORY.md#L5".to_owned(),
                scope: "shared".to_owned(),
                excerpt: "memory chunk".to_owned(),
                revision_id: None,
            },
        ],
        false,
    );
    for search in 0..5 {
        let mut hits: Vec<MemorySearchHit> = (0..9)
            .map(|j| {
                let file = (search * 3 + j) % 12;
                sample_hit(&format!("projects/p{file}.md"), "hit", "rev-1")
            })
            .collect();
        hits.push(sample_hit("MEMORY.md", "baseline hit", "rev-1"));
        store.record_search(&tid, None, &format!("query {search}"), None, &hits, false);
    }

    let receipt = store
        .receipt_for_turn(&tid, "turn-dedup")
        .expect("receipt recorded");
    let shown = recalled_or_provided(&receipt);
    // MEMORY.md, USER.md and projects/p0.md..p11.md.
    assert_eq!(shown.len(), 14, "one entry per memory file: {shown:#?}");
    assert!(!receipt.truncated);
    let mut sources: Vec<&str> = shown.iter().filter_map(|e| e.path.as_deref()).collect();
    sources.sort_unstable();
    sources.dedup();
    assert_eq!(sources.len(), 14);
    // The provided L1 entries keep their kind; recall/search repeats merge into them.
    assert_eq!(shown[0].kind, TurnMemoryEntryKind::Provided);
    assert_eq!(shown[0].path.as_deref(), Some("MEMORY.md"));
    // Chunk ids stay addressable for forget scrubbing.
    assert!(receipt.recalled_ids.contains(&"MEMORY.md:bbbb".to_owned()));
    assert!(
        receipt
            .recalled_ids
            .contains(&"projects/p0.md:aaaa".to_owned())
    );

    // Reads and writes are separate calls and stay one entry each.
    let doc = sample_doc("MEMORY.md", "# Memory\nfact", "rev-2");
    store.record_read(&tid, None, &doc);
    store.record_read(&tid, None, &doc);
    let receipt = store.receipt_for_turn(&tid, "turn-dedup").unwrap();
    let reads = receipt
        .entries
        .iter()
        .filter(|e| e.kind == TurnMemoryEntryKind::Read)
        .count();
    assert_eq!(reads, 2);
}

/// Receipts persisted before the dedup fix collapse when they are loaded again.
#[test]
fn reload_collapses_inflated_persisted_receipts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tid = ThreadId::new("thread-legacy-inflated");
    let entry = |id: &str, path: &str| TurnMemoryReceiptEntry {
        id: id.to_owned(),
        kind: TurnMemoryEntryKind::Recalled,
        memory_id: None,
        path: Some(path.to_owned()),
        scope: Some("project".to_owned()),
        source: Some(path.to_owned()),
        query: Some("q".to_owned()),
        excerpt: Some("hit".to_owned()),
        revision_id: None,
        recorded_at: "2026-12-01T00:00:00.000Z".to_owned(),
    };
    let legacy = TurnMemoryReceipt {
        thread_id: tid.as_str().to_owned(),
        turn_id: "turn-legacy".to_owned(),
        entries: (0..40)
            .map(|i| entry(&format!("tmr_{i}"), &format!("projects/p{}.md", i % 8)))
            .collect(),
        recalled_ids: Vec::new(),
        written_ids: Vec::new(),
        truncated: false,
        incomplete: false,
        updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
    };
    let abs = dir.path().join(receipt_rel_path(&tid));
    fs::create_dir_all(abs.parent().unwrap()).unwrap();
    fs::write(&abs, serde_json::to_vec(&vec![legacy]).unwrap()).unwrap();

    let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let receipt = store
        .receipt_for_turn(&tid, "turn-legacy")
        .expect("legacy receipt loads");
    assert_eq!(receipt.entries.len(), 8);
    assert_eq!(receipt.entries[0].id, "tmr_0");
    assert_eq!(receipt.recalled_ids.len(), 8);
}

/// Two recall chunks of one file share an entry; the second chunk's id survives a restart in
/// `recalled_ids`, and forgetting either chunk leaves none of its text behind.
#[test]
fn merged_chunk_ids_survive_reload_and_scrub_exactly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tid = ThreadId::new("thread-merged-chunks");
    let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let chunk = |id: &str, line: u32, excerpt: &str| RecalledReceiptItem {
        memory_id: Some(id.to_owned()),
        path: format!("projects/x.md#L{line}"),
        scope: "shared".to_owned(),
        excerpt: excerpt.to_owned(),
        revision_id: None,
    };
    store.record_recalled_items(
        &tid,
        Some("turn-x"),
        "x",
        &[chunk("x:a", 1, "alpha fact"), chunk("x:b", 9, "beta fact")],
        false,
    );
    store
        .save_thread_receipts(dir.path(), &tid)
        .expect("persist");

    let reloaded = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").expect("reloaded");
    assert_eq!(receipt.entries.len(), 1);
    assert_eq!(receipt.entries[0].memory_id.as_deref(), Some("x:a"));
    assert_eq!(receipt.entries[0].excerpt.as_deref(), Some("alpha fact"));
    assert_eq!(
        receipt.recalled_ids,
        vec!["x:a".to_owned(), "x:b".to_owned()]
    );

    reloaded.scrub_forgotten(&tid, Some("x:b"), &[], &[]);
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
    assert_eq!(receipt.recalled_ids, vec!["x:a".to_owned()]);
    assert!(
        !serde_json::to_string(&receipt).unwrap().contains("beta"),
        "forgotten chunk text must not be stored"
    );

    reloaded.scrub_forgotten(&tid, Some("x:a"), &[], &[]);
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
    assert!(receipt.entries[0].excerpt.is_none());
    assert!(receipt.recalled_ids.is_empty());

    // A later id-less search hit in the same file must not refill text under the scrubbed id.
    reloaded.record_search(
        &tid,
        Some("turn-x"),
        "x",
        None,
        &[sample_hit("projects/x.md", "gamma fact", "rev-1")],
        false,
    );
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
    assert_eq!(receipt.entries.len(), 1);
    assert_eq!(receipt.entries[0].memory_id.as_deref(), Some("x:a"));
    assert!(receipt.entries[0].excerpt.is_none());
}

/// An id-less search excerpt that comes first never takes a recall chunk's id.
#[test]
fn search_text_never_takes_a_later_chunk_id() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-search-then-recall");
    store.record_search(
        &tid,
        Some("turn-y"),
        "y",
        None,
        &[sample_hit("projects/y.md", "beta fact", "rev-1")],
        false,
    );
    store.record_recalled_items(
        &tid,
        Some("turn-y"),
        "y",
        &[RecalledReceiptItem {
            memory_id: Some("y:a".to_owned()),
            path: "projects/y.md#L2".to_owned(),
            scope: "shared".to_owned(),
            excerpt: "alpha fact".to_owned(),
            revision_id: None,
        }],
        false,
    );
    let receipt = store.receipt_for_turn(&tid, "turn-y").unwrap();
    assert_eq!(receipt.entries.len(), 1);
    assert!(receipt.entries[0].memory_id.is_none());
    assert_eq!(receipt.entries[0].excerpt.as_deref(), Some("beta fact"));
    assert!(receipt.recalled_ids.contains(&"y:a".to_owned()));
    assert!(!serde_json::to_string(&receipt).unwrap().contains("alpha"));
}
