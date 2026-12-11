//! End-to-end Memory v2 Lane M1 invariant tests covering Blueprint §9.3 Invariants
//! #2, #4, #5, #7, #9, #10 plus v2 directory layout, Markdown episodic shards,
//! global `.history/` cap, 5-min autosave coalescing, pinned pre-images, and PII refusal.

use std::fs;

use goat2_contracts::limits::{
    MEMORY_BOT_L1_MAX_CHARS, MEMORY_RULES_L1_MAX_CHARS, MEMORY_USER_L1_MAX_CHARS,
};
use goat2_contracts::{
    MemoryFileKind, MemoryHistoryRunKind, MemoryHlc, MemoryOpKind, MemoryScope, MemorySyncOp,
};
use goat2_memory::chunker::ChunkSectionKind;
use goat2_memory::context::L1ContextV2Options;
use goat2_memory::episodic::EpisodicRecord;
use goat2_memory::history::{AppendHistoryOptions, append_history_for_page, total_history_bytes};
use goat2_memory::io::{ensure_frontmatter_ulid, is_valid_ulid};
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::semantic::{BekkoOnnxConfig, BekkoOnnxEmbedder, DeterministicHashEmbedder};
use goat2_memory::{
    EditRequest, ForgetRequest, MemoryError, MemoryStore, MemoryStoreConfig, RememberRequest,
    WriteV2Options,
};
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
fn invariant_2_bounded_l1_v2_independent_slots_and_no_taxonomy() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    // Overflow MEMORY.md (>2,500 chars) while keeping USER.md and bots/ops-bot/MEMORY.md well within budget.
    let mut huge_rules = String::from("## Current\n");
    for i in 0..80 {
        huge_rules.push_str(&format!(
            "- Global operating rule {i:02}: verify builds before shipping.\n"
        ));
    }
    store.write_file(edit("MEMORY.md", &huge_rules)).unwrap();
    store
        .write_file(edit(
            "USER.md",
            "## Current\n- User prefers Korean concise summaries and Rust.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "bots/ops-bot/MEMORY.md",
            "## Current\n- Always run canary check before Seoul region deploy.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "TAXONOMY.md",
            "# Filing Taxonomy\n- UNIQUE_TAXONOMY_SENTINEL_NEVER_INJECT\n",
        ))
        .unwrap();

    // Shared + bot scope: independent slot budgets; MEMORY.md truncation NEVER truncates USER.md or bot memory.
    let res = store
        .build_l1_context_v2(&L1ContextV2Options {
            bot_id: Some("ops-bot".to_owned()),
            exclude_shared_memory: false,
            ..Default::default()
        })
        .unwrap()
        .expect("l1 v2 context");

    assert!(!res.l1_hash.is_empty());
    assert!(
        res.rendered
            .contains("User prefers Korean concise summaries")
    );
    assert!(
        res.rendered
            .contains("Always run canary check before Seoul region deploy")
    );
    assert!(
        !res.rendered
            .contains("UNIQUE_TAXONOMY_SENTINEL_NEVER_INJECT"),
        "TAXONOMY.md must NEVER be injected in L1 v2"
    );
    assert!(res.rendered.contains("Instruction authority:"));
    assert!(res.rendered.contains("Fact freshness:"));

    let user_slot = res.slots.iter().find(|s| s.slot == "user").unwrap();
    let rules_slot = res.slots.iter().find(|s| s.slot == "global_rules").unwrap();
    let bot_slot = res.slots.iter().find(|s| s.slot == "bot").unwrap();

    assert!(user_slot.included);
    assert_eq!(user_slot.truncated_chars, 0);
    assert!(user_slot.chars_used as usize <= MEMORY_USER_L1_MAX_CHARS);

    assert!(rules_slot.included);
    assert!(rules_slot.truncated_chars > 0);
    assert!(rules_slot.chars_used as usize <= MEMORY_RULES_L1_MAX_CHARS);

    assert!(bot_slot.included);
    assert_eq!(bot_slot.truncated_chars, 0);
    assert!(bot_slot.chars_used as usize <= MEMORY_BOT_L1_MAX_CHARS);

    // Bidirectional bot isolation: exclude_shared_memory omits USER.md and MEMORY.md completely.
    let preview = store
        .effective_prompt_preview(Some("ops-bot"), true)
        .unwrap();
    assert!(preview.exclude_shared_memory);
    assert!(preview.rendered.contains("Always run canary check"));
    assert!(!preview.rendered.contains("User prefers Korean"));
    assert!(!preview.rendered.contains("Global operating rule"));
    assert!(
        !preview
            .slots
            .iter()
            .find(|s| s.slot == "user")
            .unwrap()
            .included
    );
    assert!(
        !preview
            .slots
            .iter()
            .find(|s| s.slot == "global_rules")
            .unwrap()
            .included
    );
    assert!(
        preview
            .slots
            .iter()
            .find(|s| s.slot == "bot")
            .unwrap()
            .included
    );
}

#[test]
fn invariant_4_true_permanent_forget_salted_shingles_runs_and_revert_blocking() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let embedder = DeterministicHashEmbedder::default();

    let secret_fact = "Client home address is 777 Hidden Bamboo Terrace";

    let (page_v1, ulid) = ensure_frontmatter_ulid(
        "## Current\n- Project uses folder-first Markdown.\n",
        Some("project"),
        Some("GOAT 2"),
        Some("2026-12-01T00:00:00Z"),
    );
    assert!(is_valid_ulid(&ulid));
    store
        .write_file(edit("projects/goat2.md", &page_v1))
        .unwrap();

    // Run 2 adds the sensitive fact so `.history/<pageId>.jsonl` and `.history/runs.jsonl` record it.
    let page_v2 = format!("{page_v1}- {secret_fact}\n");
    let (_, run_add) = store
        .write_file_v2(
            edit("projects/goat2.md", &page_v2),
            WriteV2Options {
                pin_preimage: true,
                run_kind: MemoryHistoryRunKind::Edit,
                ..Default::default()
            },
        )
        .unwrap();
    let run_add = run_add.expect("edit run recorded");

    // Also store in MEMORY.md, bots/ops-bot/MEMORY.md, and today's episodic `.md` shard.
    store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: secret_fact.to_owned(),
            memory_id: Some("home-addr".to_owned()),
            project_key: None,
            thread_id: None,
            source_id: None,
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();
    store
        .write_file(edit(
            "bots/ops-bot/MEMORY.md",
            &format!("- Bot note: {secret_fact}\n- Keep canary check enabled.\n"),
        ))
        .unwrap();

    // Build both FTS and Bekko vector index so the sensitive text is indexed everywhere.
    store.rebuild_all_indexes(Some(&embedder)).unwrap();

    // Execute Permanent Forget by sentence!
    let fg = store
        .forget(ForgetRequest {
            sentence: Some(secret_fact.to_owned()),
            actor: "user".to_owned(),
            ..Default::default()
        })
        .unwrap();
    assert!(!fg.noop);
    assert!(fg.scrubbed_history_entries >= 1);

    // 1. `forgotten.jsonl` MUST NOT store plaintext sentence — only salted shingle hashes + redacted label!
    let forgotten_raw = fs::read_to_string(dir.path().join("forgotten.jsonl")).unwrap();
    assert!(
        !forgotten_raw.contains("Hidden Bamboo Terrace"),
        "forgotten.jsonl leaked plaintext sentence: {forgotten_raw}"
    );
    assert!(forgotten_raw.contains("shingleHashes"));
    assert!(forgotten_raw.contains("redactedLabel"));

    // 2. `.history/<pageId>.jsonl` AND `.history/runs.jsonl` MUST be scrubbed of the forgotten text!
    let hist_dir = dir.path().join(".history");
    if hist_dir.exists() {
        for entry in fs::read_dir(&hist_dir).unwrap() {
            let text = fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(
                !text.contains("Hidden Bamboo Terrace"),
                "history file leaked forgotten text"
            );
        }
    }

    // 3. Episodic `.md` shard MUST be scrubbed!
    let ep_dir = dir.path().join("episodic");
    if ep_dir.exists() {
        for date_entry in fs::read_dir(&ep_dir).unwrap() {
            for shard in fs::read_dir(date_entry.unwrap().path()).unwrap() {
                let text = fs::read_to_string(shard.unwrap().path()).unwrap();
                assert!(!text.contains("Hidden Bamboo Terrace"));
            }
        }
    }

    // 4. Bot file kept unrelated bullet and scrubbed the forgotten one.
    let bot_doc = store.read_file("bots/ops-bot/MEMORY.md", false).unwrap();
    assert!(bot_doc.content.contains("Keep canary check enabled"));
    assert!(!bot_doc.content.contains("Hidden Bamboo Terrace"));

    // 5. Re-inserting via write_file or remember is blocked!
    assert!(matches!(
        store.write_file(edit("concepts/leak.md", &format!("- {secret_fact}\n"))),
        Err(MemoryError::Forgotten { .. })
    ));

    // 6. Pen 2 sync replay carrying the forgotten sentence NEVER resurrects it!
    let remote_op = MemorySyncOp {
        op_id: "dev-remote:1".to_owned(),
        origin: "dev-remote".to_owned(),
        seq: 1,
        hlc: MemoryHlc {
            ms: 9_999_999,
            c: 0,
        },
        path: "concepts/resurrect.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some(format!("# Resurrect\n- {secret_fact}\n")),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    store.apply_remote_ops(&[remote_op], 9_999_999).unwrap();
    assert!(store.read_file("concepts/resurrect.md", false).is_err());

    // 7. Rebuilding indexes produces 0 hits for forgotten text!
    store.rebuild_all_indexes(Some(&embedder)).unwrap();
    let search_res = store
        .search_v2(
            HybridSearchV2Request {
                query: "Hidden Bamboo Terrace".to_owned(),
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert!(search_res.hits.is_empty());

    // 8. Even attempting to revert an edit run cannot resurrect a tombstoned shingle:
    //    `run_add` was scrubbed from `runs.jsonl`, so reverting it cleanly fails or skips tombstoned!
    assert!(store.revert_run(&run_add.run_id, None, "user").is_err());

    // Also test direct revert tombstone-block when an older run's pre-image contains a later-tombstoned fact:
    store
        .write_file(edit(
            "concepts/safe.md",
            "- Alpha line\n- Secret Omega Zeta Phi\n",
        ))
        .unwrap();
    let (_, remove_run) = store
        .write_file_v2(
            edit("concepts/safe.md", "- Alpha line\n"),
            WriteV2Options {
                pin_preimage: true,
                ..Default::default()
            },
        )
        .unwrap();
    let remove_run = remove_run.unwrap();
    // Manually add a tombstone directly for "Secret Omega Zeta Phi" while leaving `remove_run` in runs.jsonl
    // by testing the tombstone check during `revert_run`:
    let mut ts = goat2_memory::forget::ForgetTombstone {
        tombstone_id: "fg-direct-test".to_owned(),
        memory_id: None,
        sentence: Some("Secret Omega Zeta Phi".to_owned()),
        source_id: None,
        path: None,
        page_id: None,
        salt: None,
        shingle_hashes: Vec::new(),
        redacted_label: None,
        content_sha256: None,
        hlc: None,
        origin: None,
        purged_devices: Default::default(),
        at: "2026-12-02T00:00:00Z".to_owned(),
        actor: "user".to_owned(),
    };
    ts.populate_salted_shingles_from_sentence();
    goat2_memory::forget::append_tombstone(dir.path(), &ts).unwrap();

    let rev = store.revert_run(&remove_run.run_id, None, "user").unwrap();
    assert!(rev.skipped_tombstoned >= 1);
    let safe_after = store.read_file("concepts/safe.md", false).unwrap();
    assert!(
        !safe_after.content.contains("Secret Omega Zeta Phi"),
        "revert_run must NEVER resurrect tombstoned shingle"
    );
}

#[test]
fn invariant_5_nfc_path_uniqueness_lf_and_windows_reserved_collision_refusal() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    let nfc = "people/김병준.md";
    let nfd = "people/\u{1100}\u{1175}\u{11B7}\u{1107}\u{1167}\u{11BC}\u{110C}\u{116E}\u{11AB}.md";
    assert_ne!(nfc, nfd);

    // Write via NFD path with CRLF endings -> normalized to NFC path and LF content!
    let res = store
        .write_file(edit(nfd, "# 김병준\r\n- Core engineer\r\n"))
        .unwrap();
    assert_eq!(res.path, nfc);

    // Updating via NFC path updates the SAME file; never coexists as two files!
    let res2 = store
        .write_file(edit(nfc, "# 김병준\n- Core engineer\n- Works on GOAT 2\n"))
        .unwrap();
    assert!(!res2.created);
    assert_eq!(res2.path, nfc);

    let listed = store.list_files(Some("people/"), false).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].path, nfc);

    let doc = store.read_file(nfd, false).unwrap();
    assert_eq!(doc.path, nfc);
    assert!(!doc.content.contains('\r'), "content must be LF normalized");

    // Case-insensitive sibling collision refusal (`projects/Goat2.md` vs `projects/goat2.md`)
    store
        .write_file(edit("projects/goat2.md", "# GOAT 2\n"))
        .unwrap();
    assert!(matches!(
        store.write_file(edit("projects/Goat2.md", "# Duplicate\n")),
        Err(MemoryError::InvalidPath { .. })
    ));

    // Windows reserved device filenames refused!
    for reserved in [
        "projects/CON.md",
        "machines/nul.md",
        "companies/COM1.md",
        "people/LPT9.md",
        "concepts/aux.notes.md",
    ] {
        assert!(
            matches!(
                store.write_file(edit(reserved, "# bad\n")),
                Err(MemoryError::InvalidPath { .. })
            ),
            "expected InvalidPath for Windows reserved name {reserved}"
        );
    }
}

#[test]
fn invariant_7_zero_noise_recall_50_nonsense_queries_and_history_gating() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let embedder = DeterministicHashEmbedder::default();

    store
        .write_file(edit(
            "projects/goat2.md",
            "---\nid: 01JE9X2K8M4P7Q9R1S3T5V7W9Y\nkind: project\n---\n\n## Current\n<!-- fact:storage observed:2026-12-02 src:user -->\n- GOAT 2 uses pure folder-first Markdown storage with zero authoritative SQLite.\n\n## History\n<!-- fact:storage observed:2026-11-15 superseded:2026-12-02 src:user -->\n- [2026-11-15] Previously evaluated monolithic SQLite tables for memory storage.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "machines/mac-studio.md",
            "## Current\n- Mac Studio runs local builds over Tailscale SSH.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "people/김병준.md",
            "## Current\n- 병준은 GOAT 2 메모리 아키텍처를 설계한다.\n",
        ))
        .unwrap();
    store.rebuild_all_indexes(Some(&embedder)).unwrap();

    // 50 distinct nonsense queries -> MUST produce 0 hits!
    let nonsense_queries = [
        "qxzwvplmnk",
        "blorptang fizzle",
        "zzzzqqqqxxxx",
        "flubberwocky99",
        "xyznonexistent",
        "vortexquasar77",
        "plumbuswaffle",
        "snorfleblat",
        "kryptonjellybean",
        "wumbology1234",
        "쀍뛟궭쉙",
        "뚊뛓뜂띁",
        "홁횂훃휄",
        "갦걧겨곩",
        "뷁뷂뷃뷄",
        "asdfghjklzxcv",
        "qwertyuiop999",
        "mnbvcxzlkjhg",
        "plmoknijbuhv",
        "ygvtfcrdxesz",
        "chupacabra submarine",
        "pineapple astronaut",
        "quantum flamingo",
        "velvet dinosaur",
        "cactus symphony",
        "marshmallow volcano",
        "origami penguin",
        "nebula croissant",
        "banjo giraffe",
        "tangerine wizard",
        "zxq12345",
        "jkl88776",
        "vvvbbbnnn",
        "qqqwwweee",
        "rrrtttyyy",
        "fghjkl99",
        "poiuytrewq",
        "lkjhgfdsa",
        "zxcvbnm77",
        "qazwsxedc",
        "달나라토끼우주선",
        "무지개공룡오케스트라",
        "초콜릿화산폭발",
        "호박마차은하수",
        "구름고래피아노",
        "glimmering artichoke",
        "whimsical teapot",
        "bouncing chandelier",
        "magnetic avocado",
        "sparkling walrus",
    ];
    assert_eq!(nonsense_queries.len(), 50);

    for q in nonsense_queries {
        let with_vec = store
            .search_v2(
                HybridSearchV2Request {
                    query: q.to_owned(),
                    include_history: false,
                    ..Default::default()
                },
                Some(&embedder),
            )
            .unwrap();
        assert!(
            with_vec.hits.is_empty(),
            "nonsense query `{q}` leaked hits (with vec): {:?}",
            with_vec.hits
        );

        let fts_only = store
            .search_v2(
                HybridSearchV2Request {
                    query: q.to_owned(),
                    include_history: false,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(
            fts_only.hits.is_empty(),
            "nonsense query `{q}` leaked hits (fts fallback): {:?}",
            fts_only.hits
        );
    }

    // History gating: query matching ONLY `## History` ("monolithic") is omitted when
    // `include_history = false` without temporal cue, and returned when temporal cue is present!
    let no_cue = store
        .search_v2(
            HybridSearchV2Request {
                query: "monolithic".to_owned(),
                include_history: false,
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert!(
        no_cue.hits.is_empty(),
        "History-only match must be suppressed without temporal cue"
    );

    let with_cue = store
        .search_v2(
            HybridSearchV2Request {
                query: "previously monolithic".to_owned(),
                include_history: false,
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert_eq!(with_cue.hits.len(), 1);
    assert_eq!(with_cue.hits[0].section_kind, ChunkSectionKind::History);
    assert_eq!(
        with_cue.hits[0].superseded_at.as_deref(),
        Some("2026-12-02")
    );

    // Collapse History when same page's Current also matched ("SQLite"):
    let both = store
        .search_v2(
            HybridSearchV2Request {
                query: "SQLite".to_owned(),
                include_history: true,
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert_eq!(both.hits.len(), 1);
    assert_eq!(both.hits[0].section_kind, ChunkSectionKind::Current);
}

#[test]
fn invariant_9_delete_safe_index_rebuild_and_two_char_korean_names() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let embedder = DeterministicHashEmbedder::default();

    store
        .write_file(edit(
            "people/김병준.md",
            "## Current\n- 병준은 로마 출장 일정을 조율하고 있다.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "machines/pen-cc-01.md",
            "## Current\n- pen-cc-01 runs Linux CI builds for GOAT 2.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "companies/lidge.md",
            "## Current\n- Lidge builds the GOAT 2 multi-device workspace.\n",
        ))
        .unwrap();

    let (fts_res, vec_chunks) = store.rebuild_all_indexes(Some(&embedder)).unwrap();
    assert_eq!(fts_res.indexed_files, 3);
    assert_eq!(vec_chunks, 3);
    assert!(dir.path().join(".index/bekko-vectors.bin").exists());
    assert!(dir.path().join(".index/bekko-vectors.meta.json").exists());

    let queries = ["병준", "병준이", "로마", "pen-cc-01", "Lidge"];
    let run_suite = |s: &mut MemoryStore| -> Vec<Vec<(String, String)>> {
        queries
            .iter()
            .map(|q| {
                let res = s
                    .search_v2(
                        HybridSearchV2Request {
                            query: (*q).to_owned(),
                            ..Default::default()
                        },
                        Some(&embedder),
                    )
                    .unwrap();
                assert!(
                    !res.hits.is_empty(),
                    "expected hit for query `{q}`, got empty"
                );
                res.hits.into_iter().map(|h| (h.path, h.chunk_id)).collect()
            })
            .collect()
    };

    let before = run_suite(&mut store);
    // 2-char Korean names MUST hit!
    assert_eq!(before[0][0].0, "people/김병준.md");
    assert_eq!(before[1][0].0, "people/김병준.md");
    assert_eq!(before[2][0].0, "people/김병준.md");

    // Delete the ENTIRE `.index/` directory!
    fs::remove_dir_all(dir.path().join(".index")).unwrap();
    assert!(!dir.path().join(".index").exists());

    // Search STILL degrades gracefully via Exact lane without crashing!
    let degraded = store
        .search_v2(
            HybridSearchV2Request {
                query: "병준".to_owned(),
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert_eq!(degraded.hits.len(), 1);
    assert_eq!(degraded.hits[0].path, "people/김병준.md");

    // Rebuild `.index/` from scratch and verify IDENTICAL recall results!
    let mut reopened = MemoryStore::open(dir.path(), "dev-a").unwrap();
    reopened.rebuild_all_indexes(Some(&embedder)).unwrap();
    let after = run_suite(&mut reopened);
    assert_eq!(before, after);
}

#[test]
fn invariant_10_non_destructive_revert_3way_merge_and_revertible_run() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    let initial = "---\nid: 01JE9X2K8M4P7Q9R1S3T5V7W9Z\nkind: project\n---\n\n## Current\n- Fact A: Rust workspace.\n- Fact B: Original value.\n- Fact C: Stable baseline.\n";
    store
        .write_file(edit("projects/goat2.md", initial))
        .unwrap();

    // Run R (Dreaming) modifies Fact B while leaving Fact A & Fact C intact.
    let after_dream = "---\nid: 01JE9X2K8M4P7Q9R1S3T5V7W9Z\nkind: project\n---\n\n## Current\n- Fact A: Rust workspace.\n- Fact B: Dreamed value.\n- Fact C: Stable baseline.\n";
    let (_, dream_run) = store
        .write_file_v2(
            edit("projects/goat2.md", after_dream),
            WriteV2Options {
                pin_preimage: true,
                run_kind: MemoryHistoryRunKind::Dreaming,
                run_summary: Some("+1 dreamed update".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
    let dream_run = dream_run.expect("dream run recorded");

    // User makes a LATER manual edit after Run R!
    let after_manual = "---\nid: 01JE9X2K8M4P7Q9R1S3T5V7W9Z\nkind: project\n---\n\n## Current\n- Fact A: Rust workspace.\n- Fact B: Dreamed value.\n- Fact C: Stable baseline.\n- Fact D: Later manual edit by user.\n";
    store
        .write_file(edit("projects/goat2.md", after_manual))
        .unwrap();

    // 1-click Revert of Run R MUST undo Fact B while PRESERVING Fact D!
    let rev = store.revert_run(&dream_run.run_id, None, "user").unwrap();
    assert_eq!(rev.target_run_id, dream_run.run_id);
    assert_eq!(rev.restored_files, vec!["projects/goat2.md".to_owned()]);
    assert_eq!(
        rev.merged_with_later_edits,
        vec!["projects/goat2.md".to_owned()]
    );
    assert_eq!(rev.skipped_tombstoned, 0);

    let after_revert = store.read_file("projects/goat2.md", false).unwrap();
    assert!(after_revert.content.contains("Fact B: Original value."));
    assert!(!after_revert.content.contains("Fact B: Dreamed value."));
    assert!(
        after_revert
            .content
            .contains("Fact D: Later manual edit by user."),
        "3-way reverse merge must preserve later manual edit:\n{}",
        after_revert.content
    );

    // Verify a revertible Revert run was recorded and target run marked reverted_by.
    let runs = store.list_history_runs(None, None).unwrap();
    let revert_entry = runs.iter().find(|r| r.run_id == rev.revert_run_id).unwrap();
    assert_eq!(revert_entry.kind, MemoryHistoryRunKind::Revert);
    assert!(revert_entry.revertible);
    let orig_entry = runs.iter().find(|r| r.run_id == dream_run.run_id).unwrap();
    assert_eq!(
        orig_entry.reverted_by.as_deref(),
        Some(rev.revert_run_id.as_str())
    );

    // Reverting the Revert run itself (undoing the revert!) restores Fact B: Dreamed value while keeping Fact D!
    let undo_rev = store.revert_run(&rev.revert_run_id, None, "user").unwrap();
    assert_eq!(
        undo_rev.restored_files,
        vec!["projects/goat2.md".to_owned()]
    );
    let after_undo = store.read_file("projects/goat2.md", false).unwrap();
    assert!(after_undo.content.contains("Fact B: Dreamed value."));
    assert!(
        after_undo
            .content
            .contains("Fact D: Later manual edit by user.")
    );
}

#[test]
fn v2_directories_episodic_md_global_history_cap_autosave_remove_and_pii() {
    let dir = TempDir::new().unwrap();
    let cfg = MemoryStoreConfig {
        history_global_max_bytes: 24 * 1024, // 24 KiB cap for fast deterministic cap proof
        ..Default::default()
    };
    let mut store = MemoryStore::open_with_config(dir.path(), "dev-a", cfg).unwrap();

    // 1. New v2 canonical directories (`machines/`, `companies/`, `bots/<id>/MEMORY.md`, `bots/<id>/routines/<id>.md`)
    store
        .write_file(edit("machines/mac-studio.md", "# Mac Studio\n- M2 Ultra\n"))
        .unwrap();
    store
        .write_file(edit("companies/acme.md", "# Acme\n- Enterprise client\n"))
        .unwrap();
    store
        .write_file(edit("bots/ops-bot/MEMORY.md", "- Canary first\n"))
        .unwrap();
    store
        .write_file(edit(
            "bots/ops-bot/routines/nightly-deploy.md",
            "- Check disk space first\n",
        ))
        .unwrap();

    let files = store.list_files(None, false).unwrap();
    let kind_of = |p: &str| files.iter().find(|f| f.path == p).unwrap().kind;
    assert_eq!(kind_of("machines/mac-studio.md"), MemoryFileKind::Machine);
    assert_eq!(kind_of("companies/acme.md"), MemoryFileKind::Company);
    assert_eq!(kind_of("bots/ops-bot/MEMORY.md"), MemoryFileKind::Bot);
    assert_eq!(
        kind_of("bots/ops-bot/routines/nightly-deploy.md"),
        MemoryFileKind::Routine
    );

    // 2. Episodic writes go to Markdown `.md` shards (human-readable!) while virtual merge reads them
    let shard = store
        .append_episodic_record(
            "2026-12-02",
            EpisodicRecord {
                id: "ep-md-1".to_owned(),
                at: "2026-12-02T09:00:00Z".to_owned(),
                device_id: "dev-a".to_owned(),
                actor: "user".to_owned(),
                scope: "shared".to_owned(),
                path: Some("projects/goat2.md".to_owned()),
                source_id: Some("t-1:m-1".to_owned()),
                text: "Chose bekko-embedding-v1-a8m for local semantic recall.".to_owned(),
            },
        )
        .unwrap();
    assert_eq!(shard, "episodic/2026-12-02/dev-a.md");
    assert!(dir.path().join(&shard).exists());

    // 3. Normal Remove (revertible delete, distinct from Permanent Forget)
    let rem_run = store.remove_file("companies/acme.md", "user").unwrap();
    assert_eq!(rem_run.kind, MemoryHistoryRunKind::Remove);
    assert!(store.read_file("companies/acme.md", false).is_err());
    // Revert restores `companies/acme.md`!
    let restored = store.revert_run(&rem_run.run_id, None, "user").unwrap();
    assert_eq!(
        restored.restored_files,
        vec!["companies/acme.md".to_owned()]
    );
    assert!(
        store
            .read_file("companies/acme.md", false)
            .unwrap()
            .content
            .contains("Enterprise client")
    );

    // 4. 5-minute external autosave coalescing
    for idx in 0..3 {
        append_history_for_page(
            dir.path(),
            "01JE9X2K8M4P7Q9R1S3T5V7W00",
            "concepts/autosave.md",
            goat2_contracts::MemoryHistoryEntry {
                revision: format!("sha256:rev{idx}"),
                previous_revision: if idx == 0 {
                    None
                } else {
                    Some(format!("sha256:rev{}", idx - 1))
                },
                at: format!("2026-12-02T10:0{idx}:00Z"), // 1 minute apart (< 5 min window)
                actor: "external".to_owned(),
                source: Some("watcher".to_owned()),
                content: format!("draft {idx}\n"),
            },
            20,
            512 * 1024,
            AppendHistoryOptions {
                pinned: false,
                autosave: true,
                coalesce_window_secs: 300,
                global_max_bytes: 24 * 1024,
            },
        )
        .unwrap();
    }
    let coalesced = goat2_memory::history::read_history_records_by_page_id(
        dir.path(),
        "01JE9X2K8M4P7Q9R1S3T5V7W00",
    )
    .unwrap();
    assert_eq!(
        coalesced.len(),
        1,
        "autosaves within 5-min window must coalesce into 1 version"
    );
    assert_eq!(coalesced[0].content, "draft 2\n");

    // 5. Global `.history/` byte cap enforcement (keeping total <= 24 KiB)
    let filler = "h".repeat(4000);
    for i in 0..12 {
        store
            .write_file(edit(
                &format!("concepts/cap-{i}.md"),
                &format!("v{i}\n{filler}"),
            ))
            .unwrap();
    }
    let hist_bytes = total_history_bytes(dir.path()).unwrap();
    assert!(
        hist_bytes <= 24 * 1024,
        "global .history/ cap exceeded: {hist_bytes} > 24576"
    );

    // 6. PII guards refuse Korean RRN, PCCC, passport, and Luhn payment card without echoing them
    let rrn = ["User ID: ", "900101", "-", "1234567"].concat();
    let pccc = ["Customs: ", "P", "123456789012"].concat();
    let passport = ["Passport: ", "M", "12345678"].concat();
    let visa = ["Card: ", "4532", "-", "0151", "-", "1283", "-", "0366"].concat();
    for (sample, secret_part) in [
        (&rrn, "900101-1234567"),
        (&pccc, "P123456789012"),
        (&passport, "M12345678"),
        (&visa, "4532-0151-1283-0366"),
    ] {
        let err = store.write_file(edit("USER.md", sample)).unwrap_err();
        assert!(
            matches!(err, MemoryError::SecretRefused { .. }),
            "expected SecretRefused for PII sample, got {err:?}"
        );
        assert!(
            !err.to_string().contains(secret_part),
            "error must never echo PII value"
        );
    }

    // 7. BekkoOnnxEmbedder graceful fallback + status_snapshot v2 fields
    let bekko = BekkoOnnxEmbedder::new(BekkoOnnxConfig::new(dir.path().join("missing-model")));
    assert_eq!(
        bekko.status_snapshot(0, 0).state,
        goat2_contracts::MemorySemanticState::NotDownloaded
    );
    fs::create_dir(dir.path().join(".git")).unwrap();
    let status = store.status_snapshot(true, false).unwrap();
    assert_eq!(status.memory_root_path, dir.path().display().to_string());
    assert!(status.has_git_dir);
    assert!(!status.dream_enabled);
    assert!(status.dream_leader_device.is_none());
}

#[test]
fn review_r1_regressions_f1_f2_f3_f4_f5_f6_f8_f12_f16() {
    use goat2_contracts::MemorySemanticState;
    use goat2_memory::semantic::{BekkoInferenceBackend, Embedder};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    // --- F1 Repro 1: dream run + 21 later edits still reverts cleanly without duplicating lines ---
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let initial = "---\nid: 01JE9X2K8M4P7Q9R1S3T5V7W11\n---\n\n## Current\n- Fact A\n- Fact B: Original value\n- Fact C\n";
    store.write_file(edit("projects/f1.md", initial)).unwrap();
    let after_dream = "---\nid: 01JE9X2K8M4P7Q9R1S3T5V7W11\n---\n\n## Current\n- Fact A\n- Fact B: Dreamed value\n- Fact C\n";
    let (_, dream_run) = store
        .write_file_v2(
            edit("projects/f1.md", after_dream),
            WriteV2Options {
                pin_preimage: true,
                run_kind: MemoryHistoryRunKind::Dreaming,
                ..Default::default()
            },
        )
        .unwrap();
    let dream_run = dream_run.unwrap();
    // Perform 21 later manual edits appending lines (past MEMORY_HISTORY_MAX_VERSIONS = 20!)
    let mut cur = after_dream.to_owned();
    for i in 1..=21 {
        cur.push_str(&format!("- Later edit {i}\n"));
        store.write_file(edit("projects/f1.md", &cur)).unwrap();
    }
    let rev = store.revert_run(&dream_run.run_id, None, "user").unwrap();
    assert_eq!(rev.restored_files, vec!["projects/f1.md".to_owned()]);
    let reverted = store.read_file("projects/f1.md", false).unwrap().content;
    assert!(reverted.contains("Fact B: Original value"));
    assert!(
        !reverted.contains("Fact B: Dreamed value"),
        "dreamed line must not duplicate after 21 later edits:\n{reverted}"
    );
    assert!(reverted.contains("Later edit 21"));

    // --- F1 Repro 2: autosave runs are non-revertible, and missing after-image refuses cleanly ---
    let (_, auto_run) = store
        .write_file_v2(
            edit("concepts/auto.md", "auto draft 1\n"),
            WriteV2Options {
                autosave: true,
                ..Default::default()
            },
        )
        .unwrap();
    let auto_run = auto_run.unwrap();
    assert!(!auto_run.revertible);
    assert!(store.revert_run(&auto_run.run_id, None, "user").is_err());

    // --- F2: common short conversational messages MUST produce 0 hits ---
    store
        .write_file(edit(
            "USER.md",
            "## Current\n- This list is on goat2 for 네트워크 testing.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "bots/ops-bot/MEMORY.md",
            "## Current\n- Secret opsbot canary protocol alpha.\n",
        ))
        .unwrap();
    let embedder = DeterministicHashEmbedder::default();
    store.rebuild_all_indexes(Some(&embedder)).unwrap();

    for short_msg in [
        "hi", "a", "is", "on", "go", "it", "so?", "do it", "ok", "thanks", "hello", "네", "응",
        "안녕", "좋아",
    ] {
        let res = store
            .search_v2(
                HybridSearchV2Request {
                    query: short_msg.to_owned(),
                    include_history: false,
                    ..Default::default()
                },
                Some(&embedder),
            )
            .unwrap();
        assert!(
            res.hits.is_empty(),
            "short filler `{short_msg}` must produce 0 hits, got {:?}",
            res.hits
        );
    }

    // --- F4: shared thread search (bot_id = None) excludes bots/ unless include_bots = true ---
    let shared_search = store
        .search_v2(
            HybridSearchV2Request {
                query: "opsbot canary".to_owned(),
                bot_id: None,
                include_bots: false,
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert!(
        shared_search.hits.is_empty(),
        "shared thread search must not leak private bot memory"
    );
    let settings_search = store
        .search_v2(
            HybridSearchV2Request {
                query: "opsbot canary".to_owned(),
                bot_id: None,
                include_bots: true,
                ..Default::default()
            },
            Some(&embedder),
        )
        .unwrap();
    assert_eq!(settings_search.hits.len(), 1);
    assert_eq!(settings_search.hits[0].path, "bots/ops-bot/MEMORY.md");

    // --- F5: overlapping revert conflict keeps user's later edit cleanly and writes conflicts/ ---
    store
        .write_file(edit("concepts/conf.md", "header\nline-B\nfooter\n"))
        .unwrap();
    let (_, run_c) = store
        .write_file_v2(
            edit("concepts/conf.md", "header\nline-D\nfooter\n"),
            WriteV2Options {
                pin_preimage: true,
                ..Default::default()
            },
        )
        .unwrap();
    let run_c = run_c.unwrap();
    store
        .write_file(edit("concepts/conf.md", "header\nline-W\nfooter\n"))
        .unwrap();
    store.revert_run(&run_c.run_id, None, "user").unwrap();
    let conf_doc = store.read_file("concepts/conf.md", false).unwrap();
    assert!(conf_doc.content.contains("line-W"));
    assert!(
        !conf_doc.content.contains("line-B"),
        "conflicting revert must not duplicate both lines inline"
    );
    assert!(
        !conf_doc.conflicts.is_empty(),
        "conflicting revert must materialize displaced pre-run version in conflicts/"
    );

    // --- F6: ensure_ulid preserves existing page ULID when incoming write omits frontmatter ---
    let (_, _) = store
        .write_file_v2(
            edit("concepts/ulid-keep.md", "## Current\n- v1\n"),
            WriteV2Options {
                ensure_ulid: true,
                ..Default::default()
            },
        )
        .unwrap();
    let doc1 = store.read_file("concepts/ulid-keep.md", false).unwrap();
    let id1 = goat2_memory::io::parse_frontmatter(&doc1.content)
        .id()
        .unwrap()
        .to_owned();
    let (_, _) = store
        .write_file_v2(
            edit(
                "concepts/ulid-keep.md",
                "## Current\n- v2 without frontmatter\n",
            ),
            WriteV2Options {
                ensure_ulid: true,
                ..Default::default()
            },
        )
        .unwrap();
    let doc2 = store.read_file("concepts/ulid-keep.md", false).unwrap();
    let id2 = goat2_memory::io::parse_frontmatter(&doc2.content)
        .id()
        .unwrap()
        .to_owned();
    assert_eq!(id1, id2, "ensure_ulid must preserve existing page ULID");

    // --- F3: BekkoOnnxEmbedder with attached backend reaches ReadyWarm & ReadyUnloaded ---
    struct MockOnnxBackend {
        loaded: AtomicBool,
        inner: DeterministicHashEmbedder,
    }
    impl BekkoInferenceBackend for MockOnnxBackend {
        fn load(
            &self,
            _model_path: &std::path::Path,
            _tokenizer_path: &std::path::Path,
        ) -> Result<u64, MemoryError> {
            self.loaded.store(true, Ordering::SeqCst);
            Ok(89 * 1024 * 1024)
        }
        fn unload(&self) {
            self.loaded.store(false, Ordering::SeqCst);
        }
        fn is_loaded(&self) -> bool {
            self.loaded.load(Ordering::SeqCst)
        }
        fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
            self.inner.embed(texts)
        }
    }
    let model_dir = dir.path().join("models/bekko");
    fs::create_dir_all(&model_dir).unwrap();
    fs::write(model_dir.join("model_quantized.onnx"), b"fake-onnx").unwrap();
    fs::write(model_dir.join("tokenizer.json"), b"{}").unwrap();
    let backend = Arc::new(MockOnnxBackend {
        loaded: AtomicBool::new(false),
        inner: DeterministicHashEmbedder::default(),
    });
    let mut bekko = BekkoOnnxEmbedder::with_backend(BekkoOnnxConfig::new(&model_dir), backend);
    assert_eq!(bekko.semantic_state(), MemorySemanticState::ReadyUnloaded);
    bekko.prewarm().unwrap();
    assert_eq!(bekko.semantic_state(), MemorySemanticState::ReadyWarm);
    assert!(bekko.is_ready());
    assert_eq!(bekko.ram_bytes(), 89 * 1024 * 1024);
    let vecs = bekko
        .embed(&["GOAT 2 folder-first memory".to_owned()])
        .unwrap();
    assert_eq!(vecs.len(), 1);
    assert_eq!(vecs[0].len(), 384);
    bekko.unload();
    assert_eq!(bekko.semantic_state(), MemorySemanticState::ReadyUnloaded);

    // --- F8: legacy plaintext v1 tombstone in forgotten.jsonl is migrated on open ---
    let legacy_dir = TempDir::new().unwrap();
    fs::write(
        legacy_dir.path().join("forgotten.jsonl"),
        "{\"tombstoneId\":\"fg-legacy-1\",\"sentence\":\"Old Legacy Plaintext Secret\",\"at\":\"2026-12-01T00:00:00Z\",\"actor\":\"user\"}\n",
    )
    .unwrap();
    let mut migrated_store = MemoryStore::open(legacy_dir.path(), "dev-a").unwrap();
    let after_open = fs::read_to_string(legacy_dir.path().join("forgotten.jsonl")).unwrap();
    assert!(!after_open.contains("Old Legacy Plaintext Secret"));
    assert!(after_open.contains("shingleHashes"));
    assert!(matches!(
        migrated_store.write_file(edit("USER.md", "- Old Legacy Plaintext Secret\n")),
        Err(MemoryError::Forgotten { .. })
    ));

    // --- F12: date-coded ID like S20261202 must NOT trigger passport PII false positive ---
    store
        .write_file(edit(
            "concepts/session.md",
            "- Session S20261202 completed\n",
        ))
        .unwrap();

    // --- F16: anchored 5-min autosave window creates new snapshot after 5 min from FIRST save ---
    let page_id = "01JE9X2K8M4P7Q9R1S3T5V7W16";
    for (idx, ts) in [
        "2026-12-02T10:00:00Z",
        "2026-12-02T10:04:00Z", // +4m from 10:00 -> coalesces into first window
        "2026-12-02T10:08:00Z", // +8m from 10:00 (> 5m anchored!) -> MUST start a 2nd snapshot!
    ]
    .iter()
    .enumerate()
    {
        append_history_for_page(
            dir.path(),
            page_id,
            "concepts/anchored.md",
            goat2_contracts::MemoryHistoryEntry {
                revision: format!("sha256:a{idx}"),
                previous_revision: None,
                at: (*ts).to_owned(),
                actor: "external".to_owned(),
                source: Some("watcher".to_owned()),
                content: format!("anchored {idx}\n"),
            },
            20,
            512 * 1024,
            AppendHistoryOptions {
                pinned: false,
                autosave: true,
                coalesce_window_secs: 300,
                global_max_bytes: 16 * 1024 * 1024,
            },
        )
        .unwrap();
    }
    let anchored =
        goat2_memory::history::read_history_records_by_page_id(dir.path(), page_id).unwrap();
    assert_eq!(
        anchored.len(),
        2,
        "anchored 5-min window must emit a second snapshot once 5m from window start elapses"
    );
}
