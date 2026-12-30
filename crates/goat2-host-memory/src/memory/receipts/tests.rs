use super::*;
use goat2_contracts::{MemoryFileKind, MemoryMatchKind};
use goat2_memory::paths::sanitize_slug;
use serde_json::json;
use std::fs;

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

fn recalled_item(
    id: &str,
    path: &str,
    scope: &str,
    excerpt: &str,
    rev: Option<&str>,
) -> RecalledReceiptItem {
    RecalledReceiptItem {
        memory_id: Some(id.to_owned()),
        path: path.to_owned(),
        scope: scope.to_owned(),
        excerpt: excerpt.to_owned(),
        revision_id: rev.map(str::to_owned),
    }
}

fn receipt_entry(
    id: &str,
    kind: TurnMemoryEntryKind,
    memory_id: Option<&str>,
    path: &str,
    scope: &str,
    excerpt: &str,
) -> TurnMemoryReceiptEntry {
    TurnMemoryReceiptEntry {
        id: id.to_owned(),
        kind,
        memory_id: memory_id.map(str::to_owned),
        path: Some(path.to_owned()),
        scope: Some(scope.to_owned()),
        source: Some(path.to_owned()),
        query: None,
        excerpt: Some(excerpt.to_owned()),
        revision_id: None,
        recorded_at: "2026-12-01T00:00:00.000Z".to_owned(),
    }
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
    store.record_read(
        &tid,
        None,
        &sample_doc(
            "MEMORY.md",
            "# Memory\nKeep releases deterministic.",
            "rev-2",
        ),
    );
    store.record_write(
        &tid,
        None,
        Some("mem_42"),
        "projects/alpha.md",
        Some("project"),
        "rev-3",
        Some("Saved rollout preference"),
    );
    store.record_forget(
        &tid,
        None,
        &MemoryForgetResult {
            external_untouched: Vec::new(),
            tombstone_id: "tomb_99".to_owned(),
            removed_files: vec!["concepts/old.md".to_owned()],
            updated_files: Vec::new(),
            scrubbed_history_entries: 1,
            purged_ops: 0,
            removed_conflicts: 0,
            noop: false,
        },
    );

    let receipt = store.receipt_for_turn(&tid, "turn-1").unwrap();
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
        vec!["MEMORY.md", "USER.md", "projects/alpha.md"]
    );
    assert_eq!(receipt.written_ids, vec!["mem_42", "tomb_99"]);
    assert!(!receipt.truncated && !receipt.incomplete);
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
    let receipt = store.receipt_for_turn(&tid, "turn-cap").unwrap();
    assert_eq!(receipt.entries.len(), MAX_RECEIPT_ENTRIES_PER_TURN);
    assert!(receipt.truncated);
    let excerpt = receipt.entries[0].excerpt.as_deref().unwrap();
    assert!(
        excerpt.chars().count() <= MAX_RECEIPT_EXCERPT_CHARS
            && excerpt.ends_with('…')
            && excerpt.starts_with("가나다")
    );
}

#[tokio::test]
async fn purge_reports_a_receipt_that_cannot_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let svc =
        crate::memory::MemoryService::open(dir.path().to_owned(), "test", true, false).unwrap();
    fs::create_dir_all(svc.memory_root().join(".receipts/blocked.json")).unwrap();
    let since = [("blocked".into(), "2026-01-01".into())].into();
    assert!(svc.purge_threads(since).await.is_err());
}

#[test]
fn missing_and_cleared_receipts_stay_bounded_without_displacing_active_turns() {
    let dir = tempfile::tempdir().unwrap();
    let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_owned());
    let active = ThreadId::new("active");
    store.begin_turn(&active, "turn");
    for i in 0..=MAX_RECEIPT_THREADS {
        let missing = ThreadId::new(format!("missing-{i}"));
        assert!(store.latest_receipt(&missing).is_none());
        let cleared = ThreadId::new(format!("cleared-{i}"));
        store.clear_thread(&cleared).unwrap();
    }
    assert_eq!(store.active_turn(&active).as_deref(), Some("turn"));
    assert!(store.lock_state().missing_threads.len() <= MAX_RECEIPT_THREADS);
}

#[test]
fn enforces_strict_per_thread_isolation() {
    let store = TurnMemoryReceiptStore::new();
    let (a, b) = (ThreadId::new("thread-a"), ThreadId::new("thread-b"));
    let turn = "turn-shared-id";
    let threads = [(&a, "secret_a"), (&b, "secret_b")];
    for (tid, id) in threads {
        let path = format!("threads/{}.md", tid.as_str());
        store.record_write(tid, Some(turn), Some(id), &path, None, "rev", None);
    }
    for (tid, id) in threads {
        let receipt = store.receipt_for_turn(tid, turn).unwrap();
        assert_eq!(receipt.thread_id, tid.as_str());
        assert_eq!(receipt.written_ids, [id]);
    }

    store.clear_thread(&a).unwrap();
    assert!(store.receipts_for_thread(&a).is_empty() && store.receipts_for_thread(&b).len() == 1);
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
        receipt_entry(
            "",
            TurnMemoryEntryKind::Read,
            None,
            "USER.md",
            "l1",
            "Read user profile",
        ),
    );
    store.mark_incomplete(&tid, None);
    store.end_turn(&tid);
    assert_eq!(store.active_turn(&tid), None);

    let active = store.receipt_for_turn(&tid, "turn-active").unwrap();
    assert!(active.incomplete && active.recalled_ids == vec!["USER.md"]);

    store.record_for_active_or_default(
        &tid,
        receipt_entry(
            "",
            TurnMemoryEntryKind::Write,
            Some("mem_default"),
            "MEMORY.md",
            "user",
            "Fallback",
        ),
    );
    let def = store.receipt_for_turn(&tid, DEFAULT_TURN_ID).unwrap();
    assert_eq!(def.written_ids, vec!["mem_default"]);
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
    let receipt = store.receipt_for_turn(&tid, "turn-ui").unwrap();
    let tm = &to_turn_memory_envelope(&receipt)["turnMemory"];
    assert_eq!(tm["threadId"], "thread-ui");
    assert_eq!(tm["turnId"], "turn-ui");
    assert_eq!(tm["truncated"], false);
    assert_eq!(tm["incomplete"], true);
    assert!(
        tm["recalledIds"].is_array() && tm["writtenIds"].is_array() && tm["updatedAt"].is_string()
    );

    let first = &tm["entries"][0];
    assert_eq!(first["kind"], "recalled");
    assert_eq!(first["query"], "release checklist");
    assert_eq!(first["scope"], "project");
    assert_eq!(first["source"], "projects/release.md");
    assert_eq!(first["revisionId"], "sha256:abc");
    assert_eq!(first["excerpt"], "Run integration checks before shipping");
    assert!(first["recordedAt"].is_string());
}

#[test]
fn persists_and_reloads_thread_receipts_atomically() {
    let dir = tempfile::tempdir().unwrap();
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
    store.save_thread_receipts(dir.path(), &tid).unwrap();
    assert!(
        dir.path()
            .join(RECEIPTS_DIR)
            .join(format!("{}.json", sanitize_slug(tid.as_str())))
            .is_file()
    );

    let fresh = TurnMemoryReceiptStore::new();
    let loaded = fresh.load_thread_receipts(dir.path(), &tid).unwrap();
    let ids: Vec<_> = loaded.iter().map(|r| r.turn_id.as_str()).collect();
    assert_eq!(ids, ["turn-1", "turn-2"]);
    let second = fresh.receipt_for_turn(&tid, "turn-2").unwrap();
    assert_eq!(second.written_ids, ["mem_persist"]);
    let missing = ThreadId::new("thread-never-saved");
    assert!(
        fresh
            .load_thread_receipts(dir.path(), &missing)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn record_recalled_items_captures_chunk_ids_scope_and_paths() {
    let tid = ThreadId::new("thread-recalled-items");
    let store = TurnMemoryReceiptStore::new();
    let items = vec![
        recalled_item(
            "01JE9PAGE:abcdef0123456789",
            "projects/goat2.md#L12",
            "shared",
            "Pen 2 memory sync mounts on /mesh/memory.",
            Some("sha256:rev1"),
        ),
        recalled_item(
            "bots/ops/MEMORY.md:1122334455667788",
            "bots/ops/MEMORY.md#L4",
            "bot:ops",
            "Run canary check before Seoul deploy.",
            None,
        ),
    ];
    store.record_recalled_items(&tid, Some("run-r1"), "Seoul deploy", &items, false);
    let receipt = store.receipt_for_turn(&tid, "run-r1").unwrap();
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
            "01JE9PAGE:abcdef0123456789",
            "bots/ops/MEMORY.md:1122334455667788"
        ]
    );
}

#[test]
fn lazy_loads_persisted_receipts_preserves_history_across_restarts_and_exposes_envelopes() {
    let dir = tempfile::tempdir().unwrap();
    let tid = ThreadId::new("thread-restart-lazy");
    let open = || TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());

    let first = open();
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
    first.save_thread_receipts(dir.path(), &tid).unwrap();

    let restarted = open();
    let env = restarted.latest_turn_memory_envelope(&tid).unwrap();
    assert_eq!(env["turnMemory"]["turnId"], "turn-1");
    assert_eq!(env["turnMemory"]["writtenIds"], json!(["mem-r1"]));

    restarted.begin_turn(&tid, "turn-2");
    restarted.record_provided(&tid, None, &["USER.md".to_owned()], Some("L1 context"));
    restarted.end_turn(&tid);
    restarted.save_thread_receipts(dir.path(), &tid).unwrap();

    let envelopes = restarted.turn_memory_envelopes_for_thread(&tid);
    assert_eq!(envelopes.len(), 2);
    assert_eq!(envelopes[0]["turnMemory"]["turnId"], "turn-1");
    assert_eq!(envelopes[1]["turnMemory"]["turnId"], "turn-2");

    open().scrub_forgotten(&tid, Some("mem-r1"), &[], &[]);
    let fourth = open();
    assert!(
        fourth
            .receipt_for_turn(&tid, "turn-1")
            .unwrap()
            .entries
            .iter()
            .all(|e| e.excerpt.is_none())
    );
    fourth.clear_thread(&tid).unwrap();
    assert!(open().receipts_for_thread(&tid).is_empty());
}

#[test]
fn repeated_searches_and_recall_collapse_to_unique_memories() {
    let store = TurnMemoryReceiptStore::new();
    let tid = ThreadId::new("thread-recall-dedup");
    store.begin_turn(&tid, "turn-dedup");
    let sources = ["MEMORY.md".to_owned(), "USER.md".to_owned()];
    store.record_provided(&tid, None, &sources, Some("Injected baseline memory"));
    let chunk = |id, path, text| recalled_item(id, path, "shared", text, None);
    let chunks = [
        chunk("projects/p0.md:aaaa", "projects/p0.md#L3", "p0 chunk"),
        chunk("MEMORY.md:bbbb", "MEMORY.md#L5", "memory chunk"),
    ];
    store.record_recalled_items(&tid, None, "deploy", &chunks, false);
    for search in 0..5 {
        let mut hits: Vec<MemorySearchHit> = (0..9)
            .map(|j| {
                sample_hit(
                    &format!("projects/p{}.md", (search * 3 + j) % 12),
                    "hit",
                    "rev-1",
                )
            })
            .collect();
        hits.push(sample_hit("MEMORY.md", "baseline hit", "rev-1"));
        store.record_search(&tid, None, &format!("query {search}"), None, &hits, false);
    }

    let receipt = store.receipt_for_turn(&tid, "turn-dedup").unwrap();
    let shown = recalled_or_provided(&receipt);
    assert_eq!(shown.len(), 14);
    assert!(!receipt.truncated);
    let sources: HashSet<_> = shown.iter().filter_map(|e| e.path.as_deref()).collect();
    assert_eq!(sources.len(), 14);
    assert_eq!(shown[0].kind, TurnMemoryEntryKind::Provided);
    assert_eq!(shown[0].path.as_deref(), Some("MEMORY.md"));
    for id in ["MEMORY.md:bbbb", "projects/p0.md:aaaa"] {
        assert!(receipt.recalled_ids.iter().any(|item| item == id));
    }

    let doc = sample_doc("MEMORY.md", "# Memory\nfact", "rev-2");
    store.record_read(&tid, None, &doc);
    store.record_read(&tid, None, &doc);
    let after = store.latest_receipt(&tid).unwrap();
    let reads = after
        .entries
        .iter()
        .filter(|e| e.kind == TurnMemoryEntryKind::Read);
    assert_eq!(reads.count(), 2);

    for i in 0..=MAX_RECEIPT_ENTRIES_PER_TURN {
        let hit = recalled_item(&format!("m{i}"), "MEMORY.md", "shared", "fact", None);
        store.record_recalled_items(&tid, None, "q", &[hit], false);
    }
    store.record_read(&tid, None, &sample_doc("later.md", "later", "rev-3"));
    let receipt = store.latest_receipt(&tid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    store.save_thread_receipts(dir.path(), &tid).unwrap();
    let loaded = store.load_thread_receipts(dir.path(), &tid).unwrap();
    assert_eq!(loaded[0].recalled_ids, receipt.recalled_ids);
    assert!(receipt.truncated);
    assert_eq!(receipt.recalled_ids.len(), MAX_RECEIPT_ENTRIES_PER_TURN);
}

#[test]
fn reload_collapses_inflated_persisted_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let tid = ThreadId::new("thread-legacy-inflated");
    let legacy = TurnMemoryReceipt {
        thread_id: tid.as_str().to_owned(),
        turn_id: "turn-legacy".to_owned(),
        entries: (0..40)
            .map(|i| {
                receipt_entry(
                    &format!("tmr_{i}"),
                    TurnMemoryEntryKind::Recalled,
                    None,
                    &format!("projects/p{}.md", i % 8),
                    "project",
                    "hit",
                )
            })
            .collect(),
        recalled_ids: (0..100).map(|i| format!("legacy{i}")).collect(),
        written_ids: (0..100).map(|i| format!("written{i}")).collect(),
        truncated: false,
        incomplete: false,
        updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
    };
    let abs = dir.path().join(receipt_rel_path(&tid));
    fs::create_dir_all(abs.parent().unwrap()).unwrap();
    fs::write(&abs, serde_json::to_vec(&vec![legacy]).unwrap()).unwrap();

    let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let receipt = store.receipt_for_turn(&tid, "turn-legacy").unwrap();
    assert_eq!(receipt.entries.len(), 8);
    assert_eq!(receipt.entries[0].id, "tmr_0");
    assert!(receipt.truncated);
    assert_eq!(receipt.recalled_ids.len(), MAX_RECEIPT_ENTRIES_PER_TURN);
    assert_eq!(receipt.written_ids.len(), MAX_RECEIPT_ENTRIES_PER_TURN);
}

#[test]
fn merged_chunk_ids_survive_reload_and_scrub_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let tid = ThreadId::new("thread-merged-chunks");
    let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    store.record_recalled_items(
        &tid,
        Some("turn-x"),
        "x",
        &[
            recalled_item("x:a", "projects/x.md#L1", "shared", "alpha fact", None),
            recalled_item("x:b", "projects/x.md#L9", "shared", "beta fact", None),
        ],
        false,
    );
    store.save_thread_receipts(dir.path(), &tid).unwrap();

    let reloaded = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
    assert_eq!(receipt.entries.len(), 1);
    assert_eq!(receipt.entries[0].memory_id.as_deref(), Some("x:a"));
    assert_eq!(receipt.entries[0].excerpt.as_deref(), Some("alpha fact"));
    assert_eq!(receipt.recalled_ids, vec!["x:a", "x:b"]);

    reloaded.scrub_forgotten(&tid, Some("x:b"), &[], &[]);
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
    assert_eq!(receipt.recalled_ids, vec!["x:a"]);
    assert!(!serde_json::to_string(&receipt).unwrap().contains("beta"));

    reloaded.scrub_forgotten(&tid, Some("x:a"), &[], &[]);
    let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
    assert!(receipt.entries[0].excerpt.is_none() && receipt.recalled_ids.is_empty());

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
        &[recalled_item(
            "y:a",
            "projects/y.md#L2",
            "shared",
            "alpha fact",
            None,
        )],
        false,
    );
    let receipt = store.receipt_for_turn(&tid, "turn-y").unwrap();
    assert_eq!(receipt.entries.len(), 1);
    assert!(receipt.entries[0].memory_id.is_none());
    assert_eq!(receipt.entries[0].excerpt.as_deref(), Some("beta fact"));
    assert!(receipt.recalled_ids.contains(&"y:a".to_owned()));
    assert!(!serde_json::to_string(&receipt).unwrap().contains("alpha"));
}
