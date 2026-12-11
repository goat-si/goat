use goat2_contracts::{MemoryHlc, MemoryOpKind, MemoryScope, MemorySyncOp, MemoryVersionVector};
use goat2_memory::{
    EditRequest, ForgetRequest, MemoryError, MemoryStore, MemoryStoreConfig, RememberRequest,
    SearchRequest,
};
use tempfile::TempDir;

#[test]
fn forget_purges_all_layers_and_prevents_resurrection() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    let sensitive = "User lives at 42 Secret Maple Lane";

    // 1. Store via remember (writes MEMORY.md + today's episodic shard + .history + .index + sync_ops)
    let rem = store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: sensitive.to_owned(),
            memory_id: Some("addr-1".to_owned()),
            project_key: None,
            thread_id: None,
            source_id: Some("t-1:m-9".to_owned()),
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();

    // Also add a second unrelated fact to MEMORY.md so MEMORY.md survives partially scrubbed
    store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: "User prefers dark mode".to_owned(),
            memory_id: Some("pref-dark".to_owned()),
            project_key: None,
            thread_id: None,
            source_id: None,
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();

    // 2. Also write into a scoped page and a conflict file
    store
        .write_file(EditRequest {
            path: "people/jun.md".to_owned(),
            content: format!("# Jun\n- {sensitive}\n"),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();
    store
        .write_file(EditRequest {
            path: "conflicts/people__jun.md/1000-0-dev-b.md".to_owned(),
            content: format!("# Conflict\n- {sensitive}\n"),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();

    // 3. Also buffer an out-of-order inbox op carrying the sensitive text
    let buffered_op = MemorySyncOp {
        op_id: "dev-z:5".to_owned(),
        origin: "dev-z".to_owned(),
        seq: 5,
        hlc: MemoryHlc { ms: 2000, c: 0 },
        path: "concepts/temp.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some(format!("- {sensitive}\n")),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    let batch = store.apply_remote_ops(&[buffered_op], 2000).unwrap();
    assert_eq!(batch.buffered_ops, 1);

    // Execute forget by sentence
    let fg = store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some(sensitive.to_owned()),
            source_id: None,
            path: None,
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    assert!(!fg.noop);
    assert!(fg.removed_conflicts >= 1);
    assert!(fg.scrubbed_history_entries >= 1);
    assert!(fg.purged_ops >= 1);
    assert!(fg.updated_files.iter().any(|p| p == "MEMORY.md"));
    assert!(fg.removed_files.iter().any(|p| p == "people/jun.md"));

    // Verify MEMORY.md kept the unrelated fact and removed the forgotten one
    let mem = store.read_file("MEMORY.md", true).unwrap();
    assert!(mem.content.contains("User prefers dark mode"));
    assert!(!mem.content.contains(sensitive));
    for h in mem.history.unwrap() {
        assert!(
            !h.content.contains(sensitive),
            "history entry still contained forgotten sentence"
        );
    }

    // Verify search finds zero hits for forgotten sentence
    let search = store
        .search(SearchRequest {
            query: "Secret Maple Lane".to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: None,
            time_budget_ms: None,
            byte_budget: None,
        })
        .unwrap();
    assert!(search.hits.is_empty());

    // Verify sync journal no longer contains any Put/AppendEpisodic op with the sensitive text,
    // AND does contain a synced Forget op!
    let (ops, _) = store
        .ops_since(&MemoryVersionVector::default(), 1000, 10 * 1024 * 1024)
        .unwrap();
    assert!(ops.iter().any(|op| op.kind == MemoryOpKind::Forget));
    for op in &ops {
        if op.kind != MemoryOpKind::Forget {
            assert!(
                !op.body.as_deref().unwrap_or("").contains(sensitive),
                "unACKed op still contained forgotten sentence"
            );
        }
    }

    // Anti-resurrection: re-remembering or writing the forgotten sentence is refused!
    let res_err = store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: sensitive.to_owned(),
            memory_id: Some(rem.memory_id),
            project_key: None,
            thread_id: None,
            source_id: None,
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap_err();
    assert!(matches!(res_err, MemoryError::Forgotten { .. }));
}

#[test]
fn forget_is_allowed_even_when_over_hard_file_cap() {
    let dir = TempDir::new().unwrap();
    let cfg = MemoryStoreConfig {
        files_target_bytes: 2_000,
        files_hard_bytes: 4_000,
        ..Default::default()
    };

    let mut store = MemoryStore::open_with_config(dir.path(), "dev-a", cfg).unwrap();
    store
        .write_file(EditRequest {
            path: "concepts/fill.md".to_owned(),
            content: "x".repeat(3_500),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();

    // Growing write that crosses hard cap is refused
    assert!(matches!(
        store.write_file(EditRequest {
            path: "concepts/extra.md".to_owned(),
            content: "y".repeat(1_000),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        }),
        Err(MemoryError::BudgetExceeded { .. })
    ));

    // Forget is ALWAYS allowed even when at/over hard cap
    let fg = store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: None,
            source_id: None,
            path: Some("concepts/fill.md".to_owned()),
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    assert!(fg.removed_files.iter().any(|p| p == "concepts/fill.md"));
}

#[test]
fn path_only_forget_purges_old_content_without_bricking_path() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let old_text = "# Memory\n\n- Old forgotten secret line.\n";
    store
        .write_file(EditRequest {
            path: "MEMORY.md".to_owned(),
            content: old_text.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .unwrap();

    let fg = store
        .forget(ForgetRequest {
            path: Some("MEMORY.md".to_owned()),
            actor: "user".to_owned(),
            ..Default::default()
        })
        .unwrap();
    assert!(fg.removed_files.iter().any(|p| p == "MEMORY.md"));
    assert!(store.read_file("MEMORY.md", false).is_err());

    // Exact old forgotten content is still blocked from resurrecting.
    assert!(matches!(
        store.write_file(EditRequest {
            path: "MEMORY.md".to_owned(),
            content: old_text.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        }),
        Err(MemoryError::Forgotten { .. })
    ));

    // Unrelated fresh writes to MEMORY.md still succeed!
    let fresh = store
        .write_file(EditRequest {
            path: "MEMORY.md".to_owned(),
            content: "# Memory\n\n- Brand new valid preference.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .unwrap();
    assert_eq!(fresh.path, "MEMORY.md");
}

#[test]
fn forget_leaves_no_forgotten_bytes_anywhere_on_disk() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let sensitive = "Zebrafinch passport number QX7741 鵺鵼鶃鷀 hidden";
    store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: sensitive.to_owned(),
            memory_id: Some("pp-1".to_owned()),
            project_key: None,
            thread_id: None,
            source_id: Some("t-1:m-1".to_owned()),
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();
    store
        .write_file(EditRequest {
            path: "people/jun.md".to_owned(),
            content: format!("# Jun\n- {sensitive}\n- likes tea\n"),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();
    let _ = store.search(SearchRequest {
        query: "Zebrafinch".to_owned(),
        scope: None,
        project_key: None,
        thread_id: None,
        limit: None,
        time_budget_ms: None,
        byte_budget: None,
    });
    store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some(sensitive.to_owned()),
            source_id: None,
            path: None,
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    // The outgoing Forget op still names the sentence (frozen v1 wire contract, removed from
    // the journal once peers ACK it); it is the only copy allowed to remain.
    let (ops, _) = store
        .ops_since(&MemoryVersionVector::default(), 1000, 10 * 1024 * 1024)
        .unwrap();
    let pending_forget_copies = ops
        .iter()
        .filter(|op| op.kind == MemoryOpKind::Forget)
        .count();
    assert_eq!(pending_forget_copies, 1);
    let mut leaks = Vec::new();
    let mut stack = vec![dir.path().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let bytes = std::fs::read(&p).unwrap();
            let count =
                |needle: &[u8]| bytes.windows(needle.len()).filter(|w| *w == needle).count();
            // The CJK trigram sorts after every ASCII trigram, so an FTS5 index segment stores
            // it as a whole term: finding it means the trigram index still holds the row.
            let hits = count(b"QX7741") + count("鵺鵼鶃".as_bytes());
            let rel = p.strip_prefix(dir.path()).unwrap().display().to_string();
            let allowed = if rel == ".sync/sync.sqlite" {
                2 * pending_forget_copies
            } else {
                0
            };
            if hits != allowed {
                leaks.push(format!("{rel}: {hits}"));
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "forgotten bytes still on disk in: {leaks:?}"
    );
}

fn files_containing(root: &std::path::Path, needle: &[u8]) -> Vec<String> {
    let mut hits = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if std::fs::read(&p)
                .unwrap()
                .windows(needle.len())
                .any(|w| w == needle)
            {
                hits.push(p.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    hits
}

fn legacy_index_with_deleted_row(dir: &TempDir, marker: &str) {
    drop(MemoryStore::open(dir.path(), "dev-a").unwrap());
    // Recreate what an index written before secure-delete holds: a row that was edited away
    // with plain FTS5 deletes, whose trigram segment is still in the file.
    {
        let conn = rusqlite::Connection::open(dir.path().join(".index/fts.sqlite")).unwrap();
        // Hosts before this change already zeroed deleted rows (secure_delete pragma); only the
        // FTS5 segments kept them.
        conn.pragma_update(None, "secure_delete", "ON").unwrap();
        conn.execute(
            "INSERT INTO docs_fts (docs_fts, rank) VALUES ('secure-delete', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO docs_fts (path, body) VALUES ('people/old.md', ?1)",
            [format!("old secret {marker}鷀 line")],
        )
        .unwrap();
        conn.execute("DELETE FROM docs_fts WHERE path = 'people/old.md'", [])
            .unwrap();
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |_| Ok(()))
            .unwrap();
    }
    assert_eq!(
        files_containing(dir.path(), marker.as_bytes()),
        vec![".index/fts.sqlite".to_owned()],
        "precondition: the legacy segment holds the deleted row's trigram"
    );
}

#[test]
fn opening_a_legacy_index_drops_trigrams_of_rows_deleted_before_secure_delete() {
    let dir = TempDir::new().unwrap();
    let marker = "鵺鵼鶃";
    legacy_index_with_deleted_row(&dir, marker);

    drop(MemoryStore::open(dir.path(), "dev-a").unwrap());
    assert_eq!(
        files_containing(dir.path(), marker.as_bytes()),
        Vec::<String>::new()
    );
}

#[test]
fn legacy_migration_blocked_by_a_reader_stays_pending_until_purged() {
    let dir = TempDir::new().unwrap();
    let marker = "鵺鵼鶃";
    legacy_index_with_deleted_row(&dir, marker);
    let reader = rusqlite::Connection::open(dir.path().join(".index/fts.sqlite")).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM docs", [], |r| r.get(0))
        .unwrap();

    let store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    assert!(store.pending_wal_purge().is_some());
    drop(store);
    // A restart (or a crash after the migration committed) still owes the purge.
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    assert!(store.pending_wal_purge().is_some());

    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    assert!(
        store
            .compact_if_needed(1_800_000_000_000)
            .unwrap()
            .is_some()
    );
    assert!(store.pending_wal_purge().is_none());
    assert_eq!(
        files_containing(dir.path(), marker.as_bytes()),
        Vec::<String>::new()
    );
}

#[cfg(unix)]
#[test]
fn forget_removes_an_index_that_cannot_be_opened() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let sensitive = "Osprey locker pin WQ9033 noted";
    {
        let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
        store
            .remember(RememberRequest {
                taxonomy: None,
                scope: MemoryScope::User,
                text: sensitive.to_owned(),
                memory_id: None,
                project_key: None,
                thread_id: None,
                source_id: None,
                actor: "agent".to_owned(),
                provenance: None,
            })
            .unwrap();
    }
    let fts = dir.path().join(".index/fts.sqlite");
    assert!(files_containing(dir.path(), b"WQ9033").contains(&".index/fts.sqlite".to_owned()));
    std::fs::set_permissions(&fts, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&fts).is_ok() {
        // Running as root: permissions cannot make the file unopenable.
        return;
    }

    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some(sensitive.to_owned()),
            source_id: None,
            path: None,
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    assert!(store.pending_wal_purge().is_none());
    assert!(
        !fts.exists(),
        "the unreachable index still holds the forgotten text"
    );
    let leaks: Vec<String> = files_containing(dir.path(), b"WQ9033")
        .into_iter()
        .filter(|p| p != ".sync/sync.sqlite")
        .collect();
    assert!(
        leaks.is_empty(),
        "forgotten bytes still on disk in: {leaks:?}"
    );
}

#[test]
fn forget_blocked_by_a_wal_reader_is_reported_and_purged_by_maintenance() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let sensitive = "Heron vault code ZK5512 kept";
    store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: sensitive.to_owned(),
            memory_id: None,
            project_key: None,
            thread_id: None,
            source_id: None,
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();
    // Another process holds a read transaction on the index, pinning its write-ahead log.
    let reader = rusqlite::Connection::open(dir.path().join(".index/fts.sqlite")).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM docs", [], |r| r.get(0))
        .unwrap();

    let fg = store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some(sensitive.to_owned()),
            source_id: None,
            path: None,
            actor: "user".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    assert!(!fg.noop, "the forget itself is applied");
    assert!(matches!(
        store.pending_wal_purge(),
        Some(MemoryError::WalPurgeIncomplete { .. })
    ));
    assert!(files_containing(dir.path(), b"ZK5512").contains(&".index/fts.sqlite-wal".to_owned()));
    assert!(
        store.compact_if_needed(1_800_000_000_000).is_err(),
        "still blocked"
    );

    // The obligation survives a restart while the reader still holds the log.
    drop(store);
    assert!(dir.path().join(".index/wal-purge-pending").exists());
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    assert!(
        store.pending_wal_purge().is_some(),
        "restart forgot the pending purge"
    );

    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    assert!(
        store
            .compact_if_needed(1_800_000_060_000)
            .unwrap()
            .is_some()
    );
    assert!(store.pending_wal_purge().is_none());
    assert!(!dir.path().join(".index/wal-purge-pending").exists());
    let leaks: Vec<String> = files_containing(dir.path(), b"ZK5512")
        .into_iter()
        .filter(|p| p != ".sync/sync.sqlite")
        .collect();
    assert!(
        leaks.is_empty(),
        "forgotten bytes still on disk in: {leaks:?}"
    );
}
