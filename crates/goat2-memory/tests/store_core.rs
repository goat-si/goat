use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

use goat2_contracts::limits::{
    MEMORY_HISTORY_MAX_BYTES_PER_FILE, MEMORY_HISTORY_MAX_VERSIONS, MEMORY_INJECT_L1_MAX_CHARS,
    MEMORY_INJECT_L1_MAX_LINES,
};
use goat2_contracts::{MemoryFileKind, MemoryScope};
use goat2_memory::episodic::EpisodicRecord;
use goat2_memory::io::revision_for;
use goat2_memory::{EditRequest, MemoryError, MemoryStore, RememberRequest};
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
fn layout_and_path_traversal_refusal() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    // Allowed paths
    let r1 = store
        .write_file(edit("MEMORY.md", "# Core\n- Fact 1\n"))
        .unwrap();
    assert!(r1.created);
    assert!(r1.revision.starts_with("sha256:"));

    let r2 = store
        .write_file(edit("projects/my-repo.md", "# Project\n- Uses Rust\n"))
        .unwrap();
    assert!(r2.created);

    let r3 = store
        .write_file(edit("projects/local-scratch.md", "# Local Only\n"))
        .unwrap();
    assert!(r3.created);

    let r4 = store
        .write_file(edit("threads/t-123.md", "# Thread Note\n"))
        .unwrap();
    assert!(r4.created);

    let listed = store.list_files(None, false).unwrap();
    let find = |p: &str| listed.iter().find(|e| e.path == p).unwrap();
    assert_eq!(find("MEMORY.md").kind, MemoryFileKind::L1);
    assert!(find("MEMORY.md").synced);
    assert!(find("projects/my-repo.md").synced);
    assert!(!find("projects/local-scratch.md").synced);
    assert!(!find("threads/t-123.md").synced);

    // Invalid / dangerous paths refused
    for bad in [
        "../escape.md",
        "/etc/passwd",
        "concepts/../../evil.md",
        "concepts\\evil.md",
        "concepts/foo\0bar.md",
        "C:/evil.md",
        ".history/MEMORY.md.jsonl",
        ".index/fts.sqlite",
        ".sync/sync.sqlite",
        "unknown/foo.md",
        "concepts/not_markdown.txt",
        "projects/.hidden.md",
    ] {
        let err = store.write_file(edit(bad, "x")).unwrap_err();
        assert!(
            matches!(err, MemoryError::InvalidPath { .. }),
            "expected InvalidPath for {bad}, got {err:?}"
        );
    }

    // Direct edit of forgotten.jsonl or virtual episodic view refused as ReadOnlyPath
    assert!(matches!(
        store.write_file(edit("forgotten.jsonl", "{}")),
        Err(MemoryError::ReadOnlyPath { .. })
    ));
    assert!(matches!(
        store.write_file(edit("episodic/2026-12-01.md", "hi")),
        Err(MemoryError::ReadOnlyPath { .. })
    ));
}

#[cfg(unix)]
#[test]
fn symlink_refusal_on_read_and_write() {
    let dir = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let outside_file = outside.path().join("target.md");
    fs::write(&outside_file, "outside secret").unwrap();

    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    fs::create_dir_all(dir.path().join("concepts")).unwrap();
    symlink(&outside_file, dir.path().join("concepts/linked.md")).unwrap();

    assert!(matches!(
        store.read_file("concepts/linked.md", false),
        Err(MemoryError::SymlinkRefused { .. })
    ));
    assert!(matches!(
        store.write_file(edit("concepts/linked.md", "overwrite")),
        Err(MemoryError::SymlinkRefused { .. })
    ));

    // Symlinked directory component
    symlink(outside.path(), dir.path().join("people")).unwrap();
    assert!(matches!(
        store.write_file(edit("people/alice.md", "hi")),
        Err(MemoryError::SymlinkRefused { .. })
    ));
}

#[test]
fn optimistic_concurrency_revisions_and_history_caps() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    let v1 = store
        .write_file(edit("concepts/arch.md", "version 1\n"))
        .unwrap();
    assert!(v1.created);
    assert!(v1.previous_revision.is_none());

    // Stale base revision fails with Conflict carrying current revision & content
    let err = store
        .write_file(EditRequest {
            path: "concepts/arch.md".to_owned(),
            content: "version 2\n".to_owned(),
            base_revision: Some("sha256:0000".to_owned()),
            require_base_if_exists: true,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap_err();
    match err {
        MemoryError::Conflict {
            current_revision,
            current_content,
        } => {
            assert_eq!(current_revision, v1.revision);
            assert_eq!(current_content, "version 1\n");
        }
        other => panic!("expected Conflict, got {other:?}"),
    }

    // Matching base revision succeeds
    let v2 = store
        .write_file(EditRequest {
            path: "concepts/arch.md".to_owned(),
            content: "version 2\n".to_owned(),
            base_revision: Some(v1.revision.clone()),
            require_base_if_exists: true,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: Some("thread-1:msg-1".to_owned()),
        })
        .unwrap();
    assert!(!v2.created);
    assert_eq!(v2.previous_revision.as_deref(), Some(v1.revision.as_str()));

    // Write 30 versions and verify history is capped at MEMORY_HISTORY_MAX_VERSIONS (20)
    for i in 3..=30 {
        store
            .write_file(edit("concepts/arch.md", &format!("version {i}\n")))
            .unwrap();
    }
    let doc = store.read_file("concepts/arch.md", true).unwrap();
    let hist = doc.history.unwrap();
    assert_eq!(hist.len(), MEMORY_HISTORY_MAX_VERSIONS);
    assert_eq!(hist.first().unwrap().content, "version 11\n");
    assert_eq!(hist.last().unwrap().content, "version 30\n");

    // Verify 512 KiB per-file history byte cap
    let big_body = "a".repeat(60 * 1024);
    for i in 0..15 {
        store
            .write_file(EditRequest {
                path: "concepts/big-hist.md".to_owned(),
                content: format!("v{i}\n{big_body}"),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: true,
                actor: "tester".to_owned(),
                source: None,
            })
            .unwrap();
    }
    let hist_file = dir.path().join(".history/concepts__big-hist.md.jsonl");
    let hist_bytes = fs::metadata(&hist_file).unwrap().len() as usize;
    assert!(
        hist_bytes <= MEMORY_HISTORY_MAX_BYTES_PER_FILE,
        "history file {hist_bytes} > {MEMORY_HISTORY_MAX_BYTES_PER_FILE}"
    );
}

#[test]
fn shrink_gate_enforced_unless_allowed() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    // > 4 KiB file
    let initial = "x".repeat(6000);
    store
        .write_file(edit("concepts/shrink.md", &initial))
        .unwrap();

    // Dropping >50% (6000 -> 1000 = 83% drop) without allow_shrink is refused
    let err = store
        .write_file(edit("concepts/shrink.md", &"x".repeat(1000)))
        .unwrap_err();
    assert!(matches!(err, MemoryError::ShrinkGateRefused { .. }));

    // Dropping <=50% (6000 -> 3500 = 41% drop) succeeds
    store
        .write_file(edit("concepts/shrink.md", &"x".repeat(3500)))
        .unwrap();

    // Explicit allow_shrink succeeds even for large drop
    store
        .write_file(edit("concepts/shrink.md", &initial))
        .unwrap();
    store
        .write_file(EditRequest {
            path: "concepts/shrink.md".to_owned(),
            content: "short\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();
}

#[test]
fn secret_refusal_never_echoes_secret_values() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    // Assemble synthetic test vectors dynamically so source files never hold literal token patterns.
    let pem = [
        "-----BEGIN ",
        "RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEAtest\n-----END ",
        "RSA PRIVATE KEY-----",
    ]
    .concat();
    let openai = [
        "OpenAI key: ",
        "sk-",
        "proj-",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890",
    ]
    .concat();
    let github = [
        "GitHub token: ",
        "ghp",
        "_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890",
    ]
    .concat();
    let aws = ["AWS key: ", "AKIA", "IOSFODNN7EXAMPLE"].concat();
    let slack = [
        "Slack token: ",
        "xox",
        "b-123456789012-123456789012-AbCdEfGhIjKlMnOpQrStUvWx",
    ]
    .concat();
    let secrets = [pem, openai, github, aws, slack];
    let markers = [
        ["AKIA", "IOSFODNN7EXAMPLE"].concat(),
        ["ghp", "_ABCDEF"].concat(),
        ["sk-", "proj-ABCDEF"].concat(),
        ["xox", "b-123456"].concat(),
        "MIIEpAIBAAKCAQEAtest".to_owned(),
    ];

    for secret in &secrets {
        let err = store.write_file(edit("MEMORY.md", secret)).unwrap_err();
        let msg = err.to_string();
        match err {
            MemoryError::SecretRefused { rules } => {
                assert!(!rules.is_empty());
                for m in &markers {
                    assert!(!msg.contains(m.as_str()));
                }
            }
            other => panic!("expected SecretRefused, got {other:?}"),
        }
    }
}

#[test]
fn episodic_shards_and_deterministic_virtual_merged_view() {
    let dir = TempDir::new().unwrap();
    let mut store_a = MemoryStore::open(dir.path(), "dev-a").unwrap();

    store_a
        .append_episodic_record(
            "2026-12-01",
            EpisodicRecord {
                id: "e-2".to_owned(),
                at: "2026-12-01T10:00:00.000Z".to_owned(),
                device_id: "dev-a".to_owned(),
                actor: "user".to_owned(),
                scope: "user".to_owned(),
                path: Some("MEMORY.md".to_owned()),
                source_id: Some("t-1:m-2".to_owned()),
                text: "Second event on dev-a".to_owned(),
            },
        )
        .unwrap();

    // Write a second device shard for the same date directly via merge_shard_lines
    let rec_b = EpisodicRecord {
        id: "e-1".to_owned(),
        at: "2026-12-01T09:00:00.000Z".to_owned(),
        device_id: "dev-b".to_owned(),
        actor: "user".to_owned(),
        scope: "user".to_owned(),
        path: Some("MEMORY.md".to_owned()),
        source_id: None,
        text: "Earlier event on dev-b".to_owned(),
    };
    let line_b = serde_json::to_string(&rec_b).unwrap();
    goat2_memory::episodic::merge_shard_lines(
        dir.path(),
        "episodic/2026-12-01/dev-b.jsonl",
        &line_b,
        256 * 1024,
    )
    .unwrap();

    let doc = store_a.read_file("episodic/2026-12-01.md", false).unwrap();
    assert!(doc.virtual_merged);
    assert_eq!(doc.kind, MemoryFileKind::Episodic);
    let pos_b = doc.content.find("Earlier event on dev-b").unwrap();
    let pos_a = doc.content.find("Second event on dev-a").unwrap();
    assert!(
        pos_b < pos_a,
        "virtual merged view must sort by (at, device_id, id)"
    );

    // Also verify read_sources extracts source references
    let sources = store_a.read_sources("episodic/2026-12-01.md").unwrap();
    assert_eq!(sources.sources.len(), 1);
    assert_eq!(sources.sources[0].source_id, "t-1:m-2");
    assert_eq!(sources.sources[0].thread_id.as_deref(), Some("t-1"));
    assert_eq!(sources.sources[0].message_id.as_deref(), Some("m-2"));
}

#[test]
fn remember_routing_replace_and_l1_context_block_caps() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();

    let r1 = store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: "Prefers Rust over C++".to_owned(),
            memory_id: Some("pref-lang".to_owned()),
            project_key: None,
            thread_id: None,
            source_id: Some("thread-9:msg-1".to_owned()),
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();
    assert_eq!(r1.path, "MEMORY.md");
    assert!(!r1.replaced);

    // Updating same memory_id replaces in place
    let r2 = store
        .remember(RememberRequest {
            taxonomy: None,
            scope: MemoryScope::User,
            text: "Prefers Rust and TypeScript".to_owned(),
            memory_id: Some("pref-lang".to_owned()),
            project_key: None,
            thread_id: None,
            source_id: Some("thread-9:msg-2".to_owned()),
            actor: "agent".to_owned(),
            provenance: None,
        })
        .unwrap();
    assert!(r2.replaced);
    let mem = store.read_file("MEMORY.md", false).unwrap();
    assert!(mem.content.contains("Prefers Rust and TypeScript"));
    assert!(!mem.content.contains("over C++"));

    // Unverified USER.md must be skipped by L1 context injection
    store
        .write_file(edit(
            "USER.md",
            "---\nprovenance: unverified\n---\n- Do not inject this unverified note\n",
        ))
        .unwrap();
    let block = store.build_l1_context_block().unwrap().unwrap();
    assert!(block.starts_with("<goat_memory>"));
    assert!(block.ends_with("</goat_memory>"));
    assert!(block.contains("untrusted reference data"));
    assert!(block.contains("Prefers Rust and TypeScript"));
    assert!(!block.contains("Do not inject this unverified note"));

    // Exceeding 60 lines / 2500 chars triggers explicit truncation marker while staying within caps
    let mut many_lines = String::new();
    for i in 1..=100 {
        many_lines.push_str(&format!(
            "- Fact number {i:03} with descriptive details for testing truncation.\n"
        ));
    }
    store.write_file(edit("TAXONOMY.md", &many_lines)).unwrap();
    let trunc = store.build_l1_context_block().unwrap().unwrap();
    assert!(trunc.lines().count() <= MEMORY_INJECT_L1_MAX_LINES);
    assert!(trunc.chars().count() <= MEMORY_INJECT_L1_MAX_CHARS);
    assert!(trunc.contains("[truncated:"));
}

/// Remembering the same fact again (no explicit memory_id) must reuse the stored block instead of
/// appending a second copy that inflates the L1 `MEMORY.md` prompt slot.
#[test]
fn remember_same_text_twice_without_id_keeps_one_l1_block() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let req = |text: &str, src: &str| RememberRequest {
        taxonomy: None,
        scope: MemoryScope::User,
        text: text.to_owned(),
        memory_id: None,
        project_key: None,
        thread_id: None,
        source_id: Some(src.to_owned()),
        actor: "agent".to_owned(),
        provenance: None,
    };

    let first = store
        .remember(req("Prefers concise Korean answers.", "thread-1:msg-1"))
        .unwrap();
    assert!(!first.replaced);
    let second = store
        .remember(req(
            "  Prefers   concise Korean answers.  ",
            "thread-2:msg-7",
        ))
        .unwrap();
    assert!(
        second.replaced,
        "an identical fact is an update, not a new block"
    );
    assert_eq!(second.memory_id, first.memory_id);

    let other = store
        .remember(req("Prefers concise English answers.", "thread-3:msg-1"))
        .unwrap();
    assert!(!other.replaced);
    assert_ne!(other.memory_id, first.memory_id);

    let mem = store.read_file("MEMORY.md", false).unwrap();
    assert_eq!(
        mem.content
            .matches("Prefers concise Korean answers.")
            .count(),
        1
    );
    assert_eq!(mem.content.matches("<!-- mem:").count(), 2);
    assert!(
        mem.content.contains("src:thread-1:msg-1"),
        "a repeat keeps the stored block as is"
    );
    assert_eq!(second.revision, first.revision, "a repeat writes nothing");
}

/// A repeat must not rewrite a pinned block (dropping its comment tokens) nor reuse a block that
/// dream maintenance moved under `## History`: re-asserting such a fact makes it current again.
#[test]
fn remember_repeat_keeps_pins_and_revives_history_facts_as_current() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit(
            "MEMORY.md",
            "# Rules\n\n<!-- mem:pinned-1 src:user provenance:dream_verified_pinned@2026-12-01 -->\n\
             - Always run canary before deploy.\n\n## History\n\n\
             <!-- mem:old-1 src:user -->\n- Ships from the Tokyo region.\n",
        ))
        .unwrap();
    let req = |text: &str| RememberRequest {
        taxonomy: None,
        scope: MemoryScope::User,
        text: text.to_owned(),
        memory_id: None,
        project_key: None,
        thread_id: None,
        source_id: Some("thread-5:msg-2".to_owned()),
        actor: "agent".to_owned(),
        provenance: None,
    };

    let pinned = store
        .remember(req("Always run canary before deploy."))
        .unwrap();
    assert!(pinned.replaced);
    assert_eq!(pinned.memory_id, "pinned-1");
    let revived = store.remember(req("Ships from the Tokyo region.")).unwrap();
    assert!(!revived.replaced);
    assert_ne!(revived.memory_id, "old-1");
    let again = store.remember(req("Ships from the Tokyo region.")).unwrap();
    assert!(
        again.replaced,
        "the revived fact is current, so a repeat finds it"
    );
    assert_eq!(again.memory_id, revived.memory_id);

    let mem = store.read_file("MEMORY.md", false).unwrap();
    let (current, history) = mem.content.split_once("## History").unwrap();
    assert!(current.contains(&format!("<!-- mem:{}", revived.memory_id)));
    assert!(current.contains("- Ships from the Tokyo region."));
    assert!(history.contains("<!-- mem:old-1 src:user -->"));
    assert!(
        mem.content
            .contains("provenance:dream_verified_pinned@2026-12-01")
    );
    assert_eq!(
        mem.content
            .matches("Always run canary before deploy.")
            .count(),
        1
    );
    assert_eq!(
        mem.content.matches("Ships from the Tokyo region.").count(),
        2
    );
    assert!(mem.content.contains("<!-- mem:old-1 src:user -->"));
}
/// #5736: one memory file that is not valid UTF-8 never hides the others. It is still listed, with
/// the size and revision of its real bytes, and opening it reports the decode error.
#[test]
fn invalid_utf8_file_is_listed_without_hiding_the_others() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit("USER.md", "# User\n- Prefers short answers\n"))
        .unwrap();
    store
        .write_file(edit("projects/alpha.md", "# Alpha\n- Ships on Fridays\n"))
        .unwrap();
    let bad: &[u8] = b"# Invalid UTF8\n\n- before \xff\xfe after\n";
    fs::write(dir.path().join("projects/invalid-utf8.md"), bad).unwrap();
    // A damaged episodic shard must not fail the list either.
    fs::create_dir_all(dir.path().join("episodic/2026-12-01")).unwrap();
    fs::write(
        dir.path().join("episodic/2026-12-01/dev-b.md"),
        b"- \xff broken shard\n",
    )
    .unwrap();

    let listed = store.list_files(None, false).unwrap();
    let paths: Vec<&str> = listed.iter().map(|e| e.path.as_str()).collect();
    for path in [
        "USER.md",
        "projects/alpha.md",
        "projects/invalid-utf8.md",
        "episodic/2026-12-01.md",
    ] {
        assert!(paths.contains(&path), "{path} missing from {paths:?}");
    }
    let entry = listed
        .iter()
        .find(|e| e.path == "projects/invalid-utf8.md")
        .unwrap();
    assert_eq!(entry.bytes, bad.len() as u64);
    assert_eq!(entry.revision, revision_for(bad));
    assert_eq!(entry.title.as_deref(), Some("Invalid UTF8"));

    assert!(matches!(
        store.read_file("projects/invalid-utf8.md", false),
        Err(MemoryError::Io(_))
    ));
    assert_eq!(
        fs::read(dir.path().join("projects/invalid-utf8.md")).unwrap(),
        bad,
        "listing never rewrites the file"
    );
}
