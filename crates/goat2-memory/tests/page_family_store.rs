//! MEM-V25-P2 store side of page families: part/history pages are classified like their parent,
//! listed, snapshotted for sync, forgotten with their page, never allowed under `threads/`, and
//! frontmatter names rank a semantic page first in `memory.search`.

use goat2_contracts::{MemoryFileKind, MemoryHlc, MemoryOpKind, MemoryScope, MemorySyncOp};
use goat2_memory::episodic::EpisodicRecord;
use goat2_memory::paths::classify_path;
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::{EditRequest, ForgetRequest, MemoryStore};
use tempfile::TempDir;

fn edit(path: &str, content: &str) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "tester".to_owned(),
        source: None,
    }
}

#[test]
fn members_inherit_kind_and_sync_and_threads_have_none() {
    let part = classify_path("projects/goat2/part-2.md").unwrap();
    assert_eq!(part.kind, MemoryFileKind::Project);
    assert!(part.synced && part.writable_by_edit);
    assert!(!classify_path("projects/local-x/part-3.md").unwrap().synced);
    assert_eq!(
        classify_path("concepts/workflow/history.md").unwrap().kind,
        MemoryFileKind::Concept
    );
    assert_eq!(
        classify_path("sites/github.com/part-2.md").unwrap().kind,
        MemoryFileKind::Site
    );
    // Thread memory never gets members: a nested path under threads/ is refused outright, so no
    // other thread can address a "part" of a thread's private page.
    for bad in [
        "threads/thr_a/part-2.md",
        "threads/thr_a/history.md",
        "concepts/x/notes.md",
        "concepts/x/part-1.md",
        "concepts/../x/part-2.md",
        "concepts/.x/part-2.md",
    ] {
        assert!(classify_path(bad).is_err(), "{bad}");
    }
}

#[test]
fn members_are_listed_searched_and_snapshotted() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit("concepts/workflow.md", "## Current\n- Main rule.\n"))
        .unwrap();
    store
        .write_file(edit(
            "concepts/workflow/part-2.md",
            "---\ntitle: workflow (part 2)\nparent: concepts/workflow.md\n---\n\n## Current\n- Zebracrossing deploys wait for the canary.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "projects/local-box/part-2.md",
            "## Current\n- Local only.\n",
        ))
        .unwrap();
    let listed: Vec<String> = store
        .list_files(None, false)
        .unwrap()
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert!(
        listed.contains(&"concepts/workflow/part-2.md".to_owned()),
        "{listed:?}"
    );
    assert!(listed.contains(&"projects/local-box/part-2.md".to_owned()));

    store.rebuild_index().unwrap();
    let res = store
        .search_v2(
            HybridSearchV2Request {
                query: "zebracrossing canary".to_owned(),
                limit: Some(5),
                ..HybridSearchV2Request::default()
            },
            None,
        )
        .unwrap();
    assert_eq!(
        res.hits.first().map(|h| h.path.as_str()),
        Some("concepts/workflow/part-2.md")
    );

    let snapshot = format!("{:?}", store.build_snapshot(1 << 20).unwrap());
    assert!(snapshot.contains("concepts/workflow/part-2.md"));
    assert!(
        !snapshot.contains("projects/local-box/part-2.md"),
        "local- pages stay local"
    );
}

#[test]
fn forget_reaches_part_and_history_pages() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit("concepts/ops.md", "## Current\n- Ops main rule.\n"))
        .unwrap();
    store
        .write_file(edit(
            "concepts/ops/part-2.md",
            "## Current\n- The vault key lives in drawer nine.\n- Keep this one.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "concepts/ops/history.md",
            "## History\n- [2026-01-01] The vault key lives in drawer nine.\n- [2026-01-01] Old keep.\n",
        ))
        .unwrap();
    // A sentence forget scoped to the page reaches every member of its family.
    store
        .forget(ForgetRequest {
            sentence: Some("The vault key lives in drawer nine.".to_owned()),
            path: Some("concepts/ops.md".to_owned()),
            actor: "tester".to_owned(),
            ..ForgetRequest::default()
        })
        .unwrap();
    let part = store
        .read_file("concepts/ops/part-2.md", false)
        .unwrap()
        .content;
    let hist = store
        .read_file("concepts/ops/history.md", false)
        .unwrap()
        .content;
    assert!(
        !part.contains("drawer nine") && part.contains("Keep this one."),
        "{part}"
    );
    assert!(
        !hist.contains("drawer nine") && hist.contains("Old keep."),
        "{hist}"
    );

    // A path-scoped sentence forget also keeps a delayed remote Put of a member (older HLC, sent
    // before the forget reached this device) from bringing the sentence back.
    let delayed = MemorySyncOp {
        op_id: "dev-z:1".to_owned(),
        origin: "dev-z".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 1, c: 0 },
        path: "concepts/ops/part-2.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some(
            "## Current\n- The vault key lives in drawer nine.\n- Remote keep.\n".to_owned(),
        ),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    store.apply_remote_ops(&[delayed], 1).unwrap();
    let part = store
        .read_file("concepts/ops/part-2.md", false)
        .unwrap()
        .content;
    assert!(!part.contains("drawer nine"), "{part}");

    // Forgetting the whole page forgets the whole logical page: every member existing now gets
    // its own whole-path tombstone, so nothing the page moved into a member survives.
    store
        .forget(ForgetRequest {
            path: Some("concepts/ops.md".to_owned()),
            actor: "tester".to_owned(),
            ..ForgetRequest::default()
        })
        .unwrap();
    for p in [
        "concepts/ops.md",
        "concepts/ops/part-2.md",
        "concepts/ops/history.md",
    ] {
        assert!(
            store.read_file(p, false).is_err(),
            "{p} survived a whole-page forget"
        );
    }
    let tombstones = std::fs::read_to_string(dir.path().join("forgotten.jsonl")).unwrap();
    for p in ["concepts/ops/part-2.md", "concepts/ops/history.md"] {
        assert!(
            tombstones.contains(&format!("\"{p}\"")),
            "no own tombstone for {p}"
        );
    }
    // Per-member causality: a delayed Put stamped before the forget stays forgotten, a Put
    // stamped after it is a new write and lands.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let put = |seq: u64, ms: u64, body: &str| MemorySyncOp {
        op_id: format!("dev-y:{seq}"),
        origin: "dev-y".to_owned(),
        seq,
        hlc: MemoryHlc { ms, c: 0 },
        path: "concepts/ops/part-2.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some(body.to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    store
        .apply_remote_ops(&[put(1, 5, "## Current\n- Stale member line.\n")], now_ms)
        .unwrap();
    assert!(store.read_file("concepts/ops/part-2.md", false).is_err());
    store
        .apply_remote_ops(
            &[put(2, now_ms + 5_000, "## Current\n- Fresh member line.\n")],
            now_ms + 5_000,
        )
        .unwrap();
    let fresh = store
        .read_file("concepts/ops/part-2.md", false)
        .unwrap()
        .content;
    assert!(fresh.contains("Fresh member line."), "{fresh}");
}

#[test]
fn a_page_name_or_alias_ranks_its_semantic_page_first() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    // A busy episodic day that mentions the name in every line.
    for i in 0..60 {
        store
            .append_episodic_record(
                "2026-12-06",
                EpisodicRecord {
                    id: format!("ep-{i:03}"),
                    at: format!("2026-12-06T09:{:02}:00Z", i % 60),
                    device_id: "dev-a".to_owned(),
                    actor: "user".to_owned(),
                    scope: "shared".to_owned(),
                    path: None,
                    source_id: None,
                    text: format!("Run {i}: checked the Lidge Portal dashboard and the lidge portal queue again."),
                },
            )
            .unwrap();
    }
    // The semantic page never says its own name in the body.
    store
        .write_file(edit(
            "projects/7f3c9a10-1111-4222-8333-944455556666.md",
            "---\nkind: project\ntitle: Lidge Portal\naliases: [lidge-ops, 리지 포털]\ntags: [infra]\n---\n\n## Current\n- Deploys ship through the blue runner after QA sign-off.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "concepts/other.md",
            "## Current\n- Unrelated note about lunch.\n",
        ))
        .unwrap();
    store.rebuild_index().unwrap();
    let page = "projects/7f3c9a10-1111-4222-8333-944455556666.md";
    for query in ["Lidge Portal", "lidge-ops", "리지 포털"] {
        let res = store
            .search_v2(
                HybridSearchV2Request {
                    query: query.to_owned(),
                    include_history: true,
                    limit: Some(8),
                    ..HybridSearchV2Request::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(
            res.hits.first().map(|h| h.path.as_str()),
            Some(page),
            "{query}: {:?}",
            res.hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
    }
    // Scope filters still apply to the metadata lane.
    let res = store
        .search_v2(
            HybridSearchV2Request {
                query: "Lidge Portal".to_owned(),
                scope: Some(MemoryScope::Thread),
                thread_id: Some("thr_a".to_owned()),
                limit: Some(8),
                ..HybridSearchV2Request::default()
            },
            None,
        )
        .unwrap();
    assert!(res.hits.iter().all(|h| h.path != page));
}
