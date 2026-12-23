//! Contract, wire-shape, schema, and invariant tests for the memory layer and Pen 2 memory sync.

use std::collections::BTreeMap;

use goat2_contracts::codegen::{self, TS_DIR};
use goat2_contracts::limits;
use goat2_contracts::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn validator<T: schemars::JsonSchema>() -> jsonschema::Validator {
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&codegen::schema_value::<T>())
        .expect("compile JSON schema")
}

fn assert_roundtrip_and_schema<T>(value: &T) -> Value
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug + schemars::JsonSchema,
{
    let encoded = serde_json::to_value(value).expect("serialize");
    let schema = validator::<T>();
    assert!(
        schema.is_valid(&encoded),
        "schema rejected {}: {:?}",
        std::any::type_name::<T>(),
        schema.iter_errors(&encoded).collect::<Vec<_>>()
    );
    let decoded: T = serde_json::from_value(encoded.clone()).expect("deserialize");
    assert_eq!(&decoded, value);
    encoded
}

fn sample_budget() -> MemoryBudgetSnapshot {
    MemoryBudgetSnapshot {
        files_bytes: 16 * 1024,
        files_target_bytes: limits::MEMORY_FILES_TARGET_BYTES,
        files_hard_bytes: limits::MEMORY_FILES_HARD_BYTES,
        history_bytes: 4 * 1024,
        index_bytes: 64 * 1024,
        sync_journal_bytes: 8 * 1024,
        sync_journal_target_bytes: limits::MEMORY_SYNC_JOURNAL_TARGET_BYTES,
        sync_journal_hard_bytes: limits::MEMORY_SYNC_JOURNAL_HARD_BYTES,
        inbox_ops: 2,
        inbox_bytes: 1024,
        over_target: false,
        over_hard_cap: false,
    }
}

fn sample_sync_status() -> MemorySyncStatusSnapshot {
    MemorySyncStatusSnapshot {
        enabled: true,
        protocol_version: 1,
        local_seq: 42,
        journal_ops: 42,
        journal_bytes: 8 * 1024,
        inbox_ops: 0,
        snapshot_needed: false,
        peers: vec![MemorySyncPeerStatus {
            device_id: "dev-mbp".into(),
            node_id: Some("node-mbp".into()),
            name: Some("MacBook Pro".into()),
            state: MemorySyncPeerState::CaughtUp,
            last_seen_at: Some("2026-12-01T12:10:00Z".into()),
            last_synced_at: Some("2026-12-01T12:09:58Z".into()),
            pending_ops: 0,
            snapshot_needed: false,
            last_error: None,
        }],
    }
}

fn sample_status() -> MemoryStatusSnapshot {
    MemoryStatusSnapshot {
        enabled: true,
        sync_enabled: true,
        device_id: "dev-mac-studio".into(),
        file_count: 12,
        conflict_count: 0,
        tombstone_count: 1,
        index_state: MemoryIndexState::Ready,
        index_error: None,
        budget: sample_budget(),
        sync: sample_sync_status(),
        updated_at: "2026-12-01T12:10:00Z".into(),
        memory_root_path: "/tmp/goat2/memory".into(),
        semantic: MemorySemanticStatus::default(),
        episodic_retention: MemoryEpisodicRetention::Days90,
        dream_enabled: true,
        dream_require_l1_approval: true,
        dream_leader_device: Some("dev-mac-studio".into()),
        dream_pending_sessions: 3,
        dream_last_run_at: Some("2026-12-01T08:00:00Z".into()),
        dream_stage: None,
        has_git_dir: false,
        pending_l1_approval: None,
        pending_l1_approvals: Vec::new(),
        dream_model: None,
        dream_resolved_model: None,
        dream_resolved_mode: None,
        dream_fallback_reason: None,
        dream_last_run_tier: None,
        dream_last_run_model: None,
        dream_last_run_summary: None,
        dream_recent_outcomes: Vec::new(),
        tombstone_purge_progress: Vec::new(),
    }
}

#[test]
fn dream_recent_outcomes_are_additive_and_roundtrip() {
    let mut snap = sample_status();
    let empty = serde_json::to_value(&snap).unwrap();
    assert!(empty.get("dreamRecentOutcomes").is_none());

    snap.dream_recent_outcomes = vec![
        MemoryDreamRunOutcome {
            run_id: "dream-b".into(),
            status: MemoryDreamStatus::Failed,
            finished_at: "2026-12-21T10:02:00.000Z".into(),
            facts_written: 0,
            fallback_reason: None,
            note: None,
            error: Some("I/O error: disk full".into()),
        },
        MemoryDreamRunOutcome {
            run_id: "dream-a".into(),
            status: MemoryDreamStatus::Skipped,
            finished_at: "2026-12-21T10:01:00.000Z".into(),
            facts_written: 0,
            fallback_reason: None,
            note: Some("cancelled".into()),
            error: None,
        },
    ];
    let wire = assert_roundtrip_and_schema(&snap);
    let outcomes = &wire["dreamRecentOutcomes"];
    assert_eq!(outcomes[0]["runId"], "dream-b");
    assert_eq!(outcomes[0]["status"], "failed");
    assert_eq!(outcomes[0]["error"], "I/O error: disk full");
    assert!(outcomes[0].get("note").is_none());
    assert_eq!(outcomes[1]["status"], "skipped");
    assert_eq!(outcomes[1]["note"], "cancelled");
    assert_eq!(outcomes[1]["factsWritten"], 0);

    // A host that predates the field omits it; clients and older hosts' snapshots still parse.
    let mut older = wire.clone();
    older.as_object_mut().unwrap().remove("dreamRecentOutcomes");
    let parsed: MemoryStatusSnapshot = serde_json::from_value(older).unwrap();
    assert!(parsed.dream_recent_outcomes.is_empty());
    assert_eq!(MEMORY_DREAM_RECENT_OUTCOMES_MAX, 8);
}

#[test]
fn memory_limits_match_spec_and_export_to_typescript() {
    assert_eq!(limits::MEMORY_L1_FILE_MAX_BYTES, 8 * 1024);
    assert_eq!(limits::MEMORY_PAGE_MAX_BYTES, 64 * 1024);
    assert_eq!(limits::MEMORY_EPISODIC_SHARD_MAX_BYTES, 256 * 1024);
    assert_eq!(limits::MEMORY_HISTORY_MAX_VERSIONS, 20);
    assert_eq!(limits::MEMORY_HISTORY_MAX_BYTES_PER_FILE, 512 * 1024);
    assert_eq!(limits::MEMORY_FILES_TARGET_BYTES, 32 * 1024 * 1024);
    assert_eq!(limits::MEMORY_FILES_HARD_BYTES, 64 * 1024 * 1024);
    assert_eq!(limits::MEMORY_SHRINK_GATE_MIN_BYTES, 4 * 1024);
    assert_eq!(limits::MEMORY_SHRINK_GATE_MAX_DROP_PERCENT, 50);
    assert_eq!(limits::MEMORY_INJECT_L1_MAX_LINES, 60);
    assert_eq!(limits::MEMORY_INJECT_L1_MAX_CHARS, 2_500);
    assert_eq!(limits::MEMORY_SYNC_JOURNAL_TARGET_BYTES, 16 * 1024 * 1024);
    assert_eq!(limits::MEMORY_SYNC_JOURNAL_HARD_BYTES, 32 * 1024 * 1024);
    assert_eq!(limits::MEMORY_SYNC_INBOX_MAX_OPS, 4_096);
    assert_eq!(limits::MEMORY_SYNC_INBOX_MAX_BYTES, 8 * 1024 * 1024);
    assert_eq!(limits::MEMORY_SYNC_INBOX_MAX_PER_ORIGIN, 1_024);
    assert_eq!(limits::MEMORY_SYNC_INBOX_TTL_SECS, 3_600);
    assert_eq!(limits::MEMORY_SYNC_PEER_LIVE_WINDOW_SECS, 14 * 24 * 3_600);
    assert_eq!(limits::MEMORY_SYNC_GC_BATCH_ROWS, 512);
    assert_eq!(limits::MEMORY_SYNC_VACUUM_PAGES, 512);
    assert_eq!(limits::MEMORY_SYNC_SNAPSHOT_MAX_BYTES, 64 * 1024 * 1024);
    assert_eq!(limits::MEMORY_SEARCH_DEFAULT_LIMIT, 20);
    assert_eq!(limits::MEMORY_SEARCH_MAX_LIMIT, 100);
    assert_eq!(limits::MEMORY_STATUS_DEBOUNCE_MS, 500);

    let limits_ts = codegen::render_limits();
    for name in [
        "MEMORY_L1_FILE_MAX_BYTES",
        "MEMORY_PAGE_MAX_BYTES",
        "MEMORY_EPISODIC_SHARD_MAX_BYTES",
        "MEMORY_HISTORY_MAX_VERSIONS",
        "MEMORY_HISTORY_MAX_BYTES_PER_FILE",
        "MEMORY_FILES_TARGET_BYTES",
        "MEMORY_FILES_HARD_BYTES",
        "MEMORY_SHRINK_GATE_MIN_BYTES",
        "MEMORY_SHRINK_GATE_MAX_DROP_PERCENT",
        "MEMORY_INJECT_L1_MAX_LINES",
        "MEMORY_INJECT_L1_MAX_CHARS",
        "MEMORY_SYNC_JOURNAL_TARGET_BYTES",
        "MEMORY_SYNC_JOURNAL_HARD_BYTES",
        "MEMORY_SYNC_INBOX_MAX_OPS",
        "MEMORY_SYNC_INBOX_MAX_BYTES",
        "MEMORY_SYNC_INBOX_MAX_PER_ORIGIN",
        "MEMORY_SYNC_INBOX_TTL_SECS",
        "MEMORY_SYNC_PEER_LIVE_WINDOW_SECS",
        "MEMORY_SYNC_GC_BATCH_ROWS",
        "MEMORY_SYNC_VACUUM_PAGES",
        "MEMORY_SYNC_SNAPSHOT_MAX_BYTES",
        "MEMORY_SEARCH_DEFAULT_LIMIT",
        "MEMORY_SEARCH_MAX_LIMIT",
        "MEMORY_STATUS_DEBOUNCE_MS",
    ] {
        assert!(
            limits_ts.contains(&format!("export const {name} = ")),
            "limits.ts missing {name}"
        );
    }
}

#[test]
fn host_settings_memory_defaults_and_update_settings_validation() {
    let defaults = HostSettings::default();
    assert!(defaults.memory_enabled);
    assert!(defaults.memory_sync_enabled);

    // Older settings.json without memory keys decodes cleanly with defaults (sync ON).
    let legacy: HostSettingsFile = serde_json::from_value(json!({
        "version": 1,
        "settings": {}
    }))
    .expect("decode legacy settings");
    assert!(legacy.settings.memory_enabled);
    assert!(legacy.settings.memory_sync_enabled);

    // Explicit false override survives round-trip.
    let explicit_off: HostSettingsFile = serde_json::from_value(json!({
        "version": 1,
        "settings": {
            "memoryEnabled": true,
            "memorySyncEnabled": false
        }
    }))
    .expect("decode explicit off settings");
    assert!(explicit_off.settings.memory_enabled);
    assert!(!explicit_off.settings.memory_sync_enabled);
    assert_roundtrip_and_schema(&explicit_off);

    // Explicit values survive round-trip.
    let custom: HostSettingsFile = serde_json::from_value(json!({
        "version": 1,
        "settings": {
            "memoryEnabled": false,
            "memorySyncEnabled": true
        }
    }))
    .expect("decode custom settings");
    assert!(!custom.settings.memory_enabled);
    assert!(custom.settings.memory_sync_enabled);
    assert_roundtrip_and_schema(&custom);

    // UpdateSettings accepts absent or booleans and rejects null.
    let ok_frame: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "memoryEnabled": false,
        "memorySyncEnabled": true
    }))
    .expect("decode update_settings");
    assert_roundtrip_and_schema(&ok_frame);

    for bad in [
        json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "memoryEnabled": null
        }),
        json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "memorySyncEnabled": null
        }),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
        assert!(
            !validator::<ClientFrame>().is_valid(&bad),
            "schema accepted {bad}"
        );
    }
}

#[test]
fn enums_ordering_and_wire_names() {
    assert!(MemoryAccessCeiling::None < MemoryAccessCeiling::Read);
    assert!(MemoryAccessCeiling::Read < MemoryAccessCeiling::ReadWrite);
    assert!(MemoryAccessCeiling::None < MemoryAccessCeiling::ReadWrite);

    assert_eq!(
        serde_json::to_value(MemoryAccessCeiling::ReadWrite).unwrap(),
        json!("read_write")
    );
    assert_eq!(
        serde_json::to_value(MemoryScope::Project).unwrap(),
        json!("project")
    );
    assert_eq!(
        serde_json::to_value(MemoryFileKind::Tombstone).unwrap(),
        json!("tombstone")
    );
    assert_eq!(
        serde_json::to_value(MemoryMatchKind::Exact).unwrap(),
        json!("exact")
    );
    assert_eq!(
        serde_json::to_value(MemoryIncompleteReason::IndexBuilding).unwrap(),
        json!("index_building")
    );
    assert_eq!(
        serde_json::to_value(MemoryIndexState::Stale).unwrap(),
        json!("stale")
    );
    assert_eq!(
        serde_json::to_value(MemoryOpKind::AppendEpisodic).unwrap(),
        json!("append_episodic")
    );
    assert_eq!(
        serde_json::to_value(MemorySyncPeerState::SnapshotRequired).unwrap(),
        json!("snapshot_required")
    );
}

#[test]
fn hlc_and_version_vector_semantics_and_safe_wire_integers() {
    let a = MemoryHlc { ms: 100, c: 0 };
    let b = MemoryHlc { ms: 100, c: 1 };
    let c = MemoryHlc { ms: 101, c: 0 };
    assert!(a < b && b < c);

    let mut vv = MemoryVersionVector::default();
    assert_eq!(vv.get("dev-a"), 0);
    vv.advance("dev-a", 5);
    assert_eq!(vv.get("dev-a"), 5);
    vv.advance("dev-a", 3);
    assert_eq!(vv.get("dev-a"), 5, "advance must be monotonic");
    vv.advance("dev-b", 2);

    let mut other = MemoryVersionVector::default();
    other.advance("dev-a", 4);
    other.advance("dev-b", 9);
    other.advance("dev-c", 1);
    vv.merge(&other);
    assert_eq!(vv.get("dev-a"), 5);
    assert_eq!(vv.get("dev-b"), 9);
    assert_eq!(vv.get("dev-c"), 1);

    let floor_ok = MemoryVersionVector {
        entries: BTreeMap::from([("dev-a".into(), 5), ("dev-b".into(), 9)]),
    };
    assert!(!vv.is_behind(&floor_ok));

    let floor_ahead = MemoryVersionVector {
        entries: BTreeMap::from([("dev-a".into(), 6)]),
    };
    assert!(vv.is_behind(&floor_ahead));

    let floor_unseen = MemoryVersionVector {
        entries: BTreeMap::from([("dev-d".into(), 1)]),
    };
    assert!(vv.is_behind(&floor_unseen));

    let floor_zero = MemoryVersionVector {
        entries: BTreeMap::from([("dev-d".into(), 0)]),
    };
    assert!(!vv.is_behind(&floor_zero));

    // Safe integer boundaries.
    let max_hlc = MemoryHlc {
        ms: limits::MAX_SAFE_WIRE_INTEGER,
        c: 7,
    };
    assert_roundtrip_and_schema(&max_hlc);
    let over_hlc = MemoryHlc {
        ms: limits::MAX_SAFE_WIRE_INTEGER + 1,
        c: 0,
    };
    assert!(serde_json::to_value(over_hlc).is_err());
    assert!(
        serde_json::from_value::<MemoryHlc>(json!({
            "ms": limits::MAX_SAFE_WIRE_INTEGER + 1,
            "c": 0
        }))
        .is_err()
    );

    let over_vv = MemoryVersionVector {
        entries: BTreeMap::from([("dev-a".into(), limits::MAX_SAFE_WIRE_INTEGER + 1)]),
    };
    assert!(serde_json::to_value(&over_vv).is_err());
    assert!(
        serde_json::from_value::<MemoryVersionVector>(json!({
            "entries": { "dev-a": limits::MAX_SAFE_WIRE_INTEGER + 1 }
        }))
        .is_err()
    );
}

#[test]
fn all_memory_and_sync_root_types_roundtrip_and_validate() {
    let entry = MemoryFileEntry {
        entity_kind: None,
        path: "l1/profile.md".into(),
        kind: MemoryFileKind::L1,
        bytes: 256,
        revision: "rev-1".into(),
        updated_at: "2026-12-01T12:00:00Z".into(),
        synced: true,
        virtual_merged: false,
        has_conflict: false,
        provenance: None,
        title: None,
        subtitle: None,
        summary: None,
    };
    let entry_json = assert_roundtrip_and_schema(&entry);
    assert!(entry_json.get("provenance").is_none());
    // Human labels are optional and absent from the wire when unknown (older clients unchanged).
    assert!(entry_json.get("title").is_none());
    assert!(entry_json.get("subtitle").is_none());
    assert!(entry_json.get("summary").is_none());
    let labeled = MemoryFileEntry {
        entity_kind: None,
        path: "projects/0b6f4c1e-1111-4a2b-9c3d-123456789abc.md".into(),
        kind: MemoryFileKind::Project,
        title: Some("GOAT 2 데스크톱".into()),
        subtitle: Some("Project".into()),
        summary: Some("배포는 lidge에서 실행한다.".into()),
        ..entry.clone()
    };
    let labeled_json = assert_roundtrip_and_schema(&labeled);
    assert_eq!(labeled_json["title"], "GOAT 2 데스크톱");
    assert_eq!(labeled_json["subtitle"], "Project");
    assert_eq!(labeled_json["summary"], "배포는 lidge에서 실행한다.");

    let doc = MemoryFileDocument {
        path: "projects/goat2.md".into(),
        kind: MemoryFileKind::Project,
        content: "# GOAT 2\n".into(),
        revision: "rev-2".into(),
        bytes: 9,
        updated_at: "2026-12-01T12:05:00Z".into(),
        synced: true,
        virtual_merged: false,
        history: Some(vec![MemoryHistoryEntry {
            revision: "rev-1".into(),
            previous_revision: None,
            at: "2026-12-01T12:00:00Z".into(),
            actor: "user".into(),
            source: Some("thread:thr-1".into()),
            content: "# GOAT\n".into(),
        }]),
        conflicts: vec!["conflicts/projects/goat2.dev-mbp.md".into()],
    };
    assert_roundtrip_and_schema(&doc);

    let search = MemorySearchResult {
        query: "GOAT".into(),
        hits: vec![MemorySearchHit {
            external_source: None,
            path: "projects/goat2.md".into(),
            kind: MemoryFileKind::Project,
            line: 1,
            end_line: 1,
            excerpt: "# GOAT 2".into(),
            match_kind: MemoryMatchKind::Exact,
            score: -125,
            revision: "rev-2".into(),
            updated_at: "2026-12-01T12:05:00Z".into(),
        }],
        incomplete: true,
        incomplete_reasons: vec![MemoryIncompleteReason::ResultCap],
        scanned_files: 3,
    };
    assert_roundtrip_and_schema(&search);

    let edit = MemoryEditResult {
        path: "projects/goat2.md".into(),
        revision: "rev-3".into(),
        previous_revision: Some("rev-2".into()),
        bytes: 120,
        created: false,
    };
    assert_roundtrip_and_schema(&edit);

    let remember = MemoryRememberResult {
        category: None,
        memory_id: "mem-1".into(),
        path: "l1/preferences.md".into(),
        revision: "rev-4".into(),
        scope: MemoryScope::User,
        replaced: true,
    };
    assert_roundtrip_and_schema(&remember);

    let forget = MemoryForgetResult {
        external_untouched: Vec::new(),
        tombstone_id: "tomb-1".into(),
        removed_files: vec!["episodic/2026-12-01.md".into()],
        updated_files: vec!["l1/preferences.md".into()],
        scrubbed_history_entries: 2,
        purged_ops: 5,
        removed_conflicts: 1,
        noop: false,
    };
    assert_roundtrip_and_schema(&forget);

    let source = MemorySourceResult {
        path: "projects/goat2.md".into(),
        revision: "rev-2".into(),
        sources: vec![MemorySourceRef {
            source_id: "src-1".into(),
            thread_id: Some("thr-1".into()),
            message_id: Some("msg-1".into()),
            line: Some(1),
            excerpt: Some("# GOAT 2".into()),
        }],
    };
    assert_roundtrip_and_schema(&source);

    assert_roundtrip_and_schema(&sample_budget());
    assert_roundtrip_and_schema(&sample_status());

    let compact = MemoryCompactResult {
        journal_deleted_ops: 10,
        inbox_pruned_ops: 2,
        history_trimmed_entries: 4,
        reclaimed_bytes: 8192,
        budget: sample_budget(),
    };
    assert_roundtrip_and_schema(&compact);

    let rebuild = MemoryRebuildIndexResult {
        indexed_files: 12,
        duration_ms: 41,
        index_state: MemoryIndexState::Ready,
    };
    assert_roundtrip_and_schema(&rebuild);

    let op = MemorySyncOp {
        op_id: "dev-mac-studio:42".into(),
        origin: "dev-mac-studio".into(),
        seq: 42,
        hlc: MemoryHlc {
            ms: 1_796_127_000_000,
            c: 1,
        },
        path: "projects/goat2.md".into(),
        kind: MemoryOpKind::Put,
        content_sha256: Some("abc123".into()),
        body: Some("# GOAT 2\n".into()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    assert_roundtrip_and_schema(&op);
    assert_roundtrip_and_schema(&sample_sync_status());

    let vv = MemoryVersionVector {
        entries: BTreeMap::from([("dev-mac-studio".into(), 42)]),
    };
    for frame in [
        MemorySyncFrame::Hello {
            protocol_version: 1,
            device_id: "dev-mac-studio".into(),
            vector: vv.clone(),
            floor_vector: MemoryVersionVector::default(),
            snapshot_needed: false,
        },
        MemorySyncFrame::Ops {
            batch_id: "b1".into(),
            ops: vec![op],
            has_more: true,
        },
        MemorySyncFrame::Ack {
            batch_id: "b1".into(),
            vector: vv.clone(),
        },
        MemorySyncFrame::SnapshotRequest {
            since_vector: MemoryVersionVector::default(),
        },
        MemorySyncFrame::SnapshotChunk {
            snapshot_id: "s1".into(),
            seq: 0,
            total_chunks: 1,
            files: vec![MemorySnapshotFile {
                path: "l1/profile.md".into(),
                hlc: MemoryHlc {
                    ms: 1_796_127_000_000,
                    c: 0,
                },
                origin: "dev-mac-studio".into(),
                revision: "rev-1".into(),
                content: "# Profile\n".into(),
            }],
            forgotten_lines: vec!["tomb-1".into()],
            vector: vv.clone(),
        },
        MemorySyncFrame::SnapshotAck {
            snapshot_id: "s1".into(),
            vector: vv,
        },
        MemorySyncFrame::SyncError {
            code: "snapshot_too_large".into(),
            message: "Snapshot exceeded hard cap".into(),
        },
    ] {
        assert_roundtrip_and_schema(&frame);
    }
}

#[test]
fn memory_client_and_host_frames_roundtrip_and_command_values_validate() {
    let sub = ClientFrame::SubscribeMemory {
        machine: None,
        sub_id: "sub-1".into(),
    };
    assert_eq!(sub.client_request_id(), None);
    assert_roundtrip_and_schema(&sub);

    let commands = [
        ClientFrame::MemoryListFiles {
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            prefix: Some("l1/".into()),
            include_conflicts: Some(true),
        },
        ClientFrame::MemoryReadFile {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "c2".into(),
            path: "l1/profile.md".into(),
            include_history: Some(true),
        },
        ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "r3".into(),
            client_request_id: "c3".into(),
            path: "l1/profile.md".into(),
            content: "# Profile\n".into(),
            base_revision: Some("rev-1".into()),
            allow_shrink: Some(false),
        },
        ClientFrame::MemorySearch {
            machine: None,
            req_id: "r4".into(),
            client_request_id: "c4".into(),
            query: "Profile".into(),
            scope: Some(MemoryScope::User),
            project_key: Some("goat2".into()),
            thread_id: Some(ThreadId::from("thr-1")),
            limit: Some(20),
        },
        ClientFrame::MemoryForget {
            machine: None,
            req_id: "r5".into(),
            client_request_id: "c5".into(),
            memory_id: Some("mem-1".into()),
            sentence: None,
            source_id: None,
            path: Some("l1/profile.md".into()),
        },
        ClientFrame::MemorySyncNow {
            machine: None,
            req_id: "r6".into(),
            client_request_id: "c6".into(),
            device_id: Some("dev-mbp".into()),
        },
        ClientFrame::MemoryCompact {
            machine: None,
            req_id: "r7".into(),
            client_request_id: "c7".into(),
        },
        ClientFrame::MemoryRebuildIndex {
            machine: None,
            req_id: "r8".into(),
            client_request_id: "c8".into(),
        },
    ];
    for (idx, cmd) in commands.iter().enumerate() {
        let expected = format!("c{}", idx + 1);
        assert_eq!(cmd.client_request_id(), Some(expected.as_str()));
        assert_roundtrip_and_schema(cmd);
    }

    let status_frame = HostFrame::MemoryStatus {
        sub_id: "sub-1".into(),
        status: sample_status(),
    };
    assert_roundtrip_and_schema(&status_frame);

    let command_results = [
        HostFrame::command_ok(
            "r1",
            CommandValue {
                memory_files: Some(vec![MemoryFileEntry {
                    entity_kind: None,
                    path: "l1/profile.md".into(),
                    kind: MemoryFileKind::L1,
                    bytes: 10,
                    revision: "rev-1".into(),
                    updated_at: "2026-12-01T12:00:00Z".into(),
                    synced: true,
                    virtual_merged: false,
                    has_conflict: false,
                    provenance: None,
                    title: None,
                    subtitle: None,
                    summary: None,
                }]),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r2",
            CommandValue {
                memory_file: Some(Box::new(MemoryFileDocument {
                    path: "l1/profile.md".into(),
                    kind: MemoryFileKind::L1,
                    content: "# Profile\n".into(),
                    revision: "rev-1".into(),
                    bytes: 10,
                    updated_at: "2026-12-01T12:00:00Z".into(),
                    synced: true,
                    virtual_merged: false,
                    history: None,
                    conflicts: vec![],
                })),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r3",
            CommandValue {
                memory_edit: Some(Box::new(MemoryEditResult {
                    path: "l1/profile.md".into(),
                    revision: "rev-2".into(),
                    previous_revision: Some("rev-1".into()),
                    bytes: 10,
                    created: false,
                })),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r4",
            CommandValue {
                memory_search: Some(Box::new(MemorySearchResult {
                    query: "Profile".into(),
                    hits: vec![],
                    incomplete: false,
                    incomplete_reasons: vec![],
                    scanned_files: 1,
                })),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r5",
            CommandValue {
                memory_forget: Some(Box::new(MemoryForgetResult {
                    external_untouched: Vec::new(),
                    tombstone_id: "tomb-1".into(),
                    removed_files: vec![],
                    updated_files: vec![],
                    scrubbed_history_entries: 0,
                    purged_ops: 0,
                    removed_conflicts: 0,
                    noop: true,
                })),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r6",
            CommandValue {
                memory_status: Some(Box::new(sample_status())),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r7",
            CommandValue {
                memory_compact: Some(Box::new(MemoryCompactResult {
                    journal_deleted_ops: 0,
                    inbox_pruned_ops: 0,
                    history_trimmed_entries: 0,
                    reclaimed_bytes: 0,
                    budget: sample_budget(),
                })),
                ..Default::default()
            },
        ),
        HostFrame::command_ok(
            "r8",
            CommandValue {
                memory_rebuild_index: Some(MemoryRebuildIndexResult {
                    indexed_files: 1,
                    duration_ms: 5,
                    index_state: MemoryIndexState::Ready,
                }),
                ..Default::default()
            },
        ),
    ];
    for frame in &command_results {
        assert_roundtrip_and_schema(frame);
    }
}

#[test]
fn typescript_uses_number_not_bigint_for_memory_counters() {
    let files = codegen::render_typescript().expect("render ts");
    for name in [
        "MemoryFileEntry",
        "MemoryFileDocument",
        "MemorySearchHit",
        "MemoryBudgetSnapshot",
        "MemorySyncOp",
        "MemorySyncStatusSnapshot",
        "MemoryVersionVector",
        "MemoryHlc",
    ] {
        let ts = &files[&format!("{TS_DIR}/{name}.ts")];
        assert!(
            !ts.contains("bigint"),
            "{name}.ts leaked bigint instead of number:\n{ts}"
        );
    }
    assert!(files.contains_key(&format!("{TS_DIR}/MemoryAccessCeiling.ts")));
}

#[test]
fn memory_v2_limits_types_and_backward_compat_status_snapshot() {
    assert_eq!(limits::MEMORY_USER_L1_MAX_CHARS, 2_000);
    assert_eq!(limits::MEMORY_RULES_L1_MAX_CHARS, 2_500);
    assert_eq!(limits::MEMORY_BOT_L1_MAX_CHARS, 2_000);
    assert_eq!(limits::MEMORY_RECALL_MAX_HITS, 5);
    assert_eq!(limits::MEMORY_RECALL_MAX_CHARS, 2_400);
    assert_eq!(limits::MEMORY_RECALL_DEADLINE_MS, 120);
    assert_eq!(limits::MEMORY_HISTORY_GLOBAL_MAX_BYTES, 16 * 1024 * 1024);
    assert_eq!(limits::MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS, 300);
    assert_eq!(limits::MEMORY_WATCHER_DEBOUNCE_MS, 750);
    assert_eq!(limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS, 180);
    assert_eq!(limits::MEMORY_DREAM_INTERVAL_SECS, 24 * 3_600);
    assert_eq!(limits::MEMORY_DREAM_MIN_SESSIONS, 5);
    assert_eq!(limits::MEMORY_DREAM_MAX_ENTRIES_PER_RUN, 200);

    assert_eq!(
        serde_json::to_value(MemoryFileKind::Machine).unwrap(),
        json!("machine")
    );
    assert_eq!(
        serde_json::to_value(MemoryFileKind::Company).unwrap(),
        json!("company")
    );
    assert_eq!(
        serde_json::to_value(MemoryFileKind::Bot).unwrap(),
        json!("bot")
    );
    assert_eq!(
        serde_json::to_value(MemoryFileKind::Routine).unwrap(),
        json!("routine")
    );
    assert_eq!(
        serde_json::to_value(MemoryMatchKind::Semantic).unwrap(),
        json!("semantic")
    );
    assert_eq!(
        serde_json::to_value(MemoryMatchKind::Hybrid).unwrap(),
        json!("hybrid")
    );
    assert_eq!(
        serde_json::to_value(MemoryEpisodicRetention::Never).unwrap(),
        json!("never")
    );
    assert_eq!(
        serde_json::to_value(MemoryEpisodicRetention::Days30).unwrap(),
        json!("30d")
    );
    assert_eq!(
        serde_json::to_value(MemoryEpisodicRetention::Days90).unwrap(),
        json!("90d")
    );
    assert_eq!(
        serde_json::to_value(MemorySemanticState::ReadyWarm).unwrap(),
        json!("ready_warm")
    );
    assert_eq!(
        serde_json::to_value(MemorySemanticState::FallbackFtsOnly).unwrap(),
        json!("fallback_fts_only")
    );

    let semantic = MemorySemanticStatus {
        enabled: true,
        state: MemorySemanticState::ReadyWarm,
        model_id: "hotchpotch/bekko-embedding-v1-a8m".into(),
        download_percent: Some(100),
        indexed_chunks: 42,
        stale_files: 0,
        last_built_at: Some("2026-12-02T04:00:00Z".into()),
        vector_build: Some(MemoryVectorBuildStatus {
            reason: "changed_files".into(),
            provider: "bekko".into(),
            items: 2,
            chunks: 42,
            reused_chunks: Some(1_232),
            outcome: "failed".into(),
            duration_ms: Some(13),
            error: Some("embedding failed".into()),
        }),
        ram_bytes: 89 * 1024 * 1024,
        error: None,
    };
    assert_roundtrip_and_schema(&semantic);
    // A host from before `reusedChunks` omits it.
    let mut older = serde_json::to_value(&semantic).unwrap();
    let build = older["vectorBuild"].as_object_mut().unwrap();
    assert_eq!(build.remove("reusedChunks"), Some(json!(1_232)));
    let older: MemorySemanticStatus = serde_json::from_value(older).unwrap();
    assert_eq!(older.vector_build.unwrap().reused_chunks, None);

    let run = MemoryHistoryRun {
        run_id: "run-01".into(),
        kind: MemoryHistoryRunKind::Dreaming,
        at: "2026-12-02T04:00:00Z".into(),
        actor: "dream".into(),
        device_id: "home-mac".into(),
        summary: "+3 facts added, 1 moved to History".into(),
        revertible: true,
        reverted_by: None,
        files: vec![MemoryHistoryRunFileDiff {
            page_id: "01JE9X2K8M4P7Q9R1S3T5V7W9Y".into(),
            path: "projects/goat2.md".into(),
            before_revision: Some("sha256:aaa".into()),
            after_revision: Some("sha256:bbb".into()),
            unified_diff: "--- a/projects/goat2.md\n+++ b/projects/goat2.md\n".into(),
            facts_added: 3,
            facts_moved_to_history: 1,
            facts_removed: 0,
        }],
    };
    assert_roundtrip_and_schema(&run);

    let revert = MemoryRevertResult {
        revert_run_id: "rev-run-1".into(),
        target_run_id: "run-01".into(),
        restored_files: vec!["projects/goat2.md".into()],
        skipped_tombstoned: 0,
        merged_with_later_edits: vec!["projects/goat2.md".into()],
    };
    assert_roundtrip_and_schema(&revert);

    let preview = MemoryEffectivePromptPreview {
        bot_id: Some("ops-bot".into()),
        exclude_shared_memory: false,
        l1_hash: "9a3f1c8d2e7b".into(),
        slots: vec![MemoryEffectivePromptSlot {
            slot: "user".into(),
            path: Some("USER.md".into()),
            chars_used: 412,
            chars_budget: 2_000,
            truncated_chars: 0,
            included: true,
            reason: None,
        }],
        rendered: "<goat_memory></goat_memory>".into(),
    };
    assert_roundtrip_and_schema(&preview);

    // Backward-compatibility: v1 MemoryStatusSnapshot JSON without v2 fields decodes cleanly.
    let legacy_status: MemoryStatusSnapshot = serde_json::from_value(json!({
        "enabled": true,
        "syncEnabled": false,
        "deviceId": "dev-old",
        "fileCount": 3,
        "conflictCount": 0,
        "tombstoneCount": 0,
        "indexState": "ready",
        "budget": sample_budget(),
        "sync": sample_sync_status(),
        "updatedAt": "2026-12-01T00:00:00Z"
    }))
    .expect("decode legacy MemoryStatusSnapshot");
    assert_eq!(
        legacy_status.episodic_retention,
        MemoryEpisodicRetention::Days90
    );
    assert_eq!(legacy_status.memory_root_path, "");
    assert!(!legacy_status.has_git_dir);
    assert!(legacy_status.pending_l1_approval.is_none());
    assert!(legacy_status.tombstone_purge_progress.is_empty());
}

#[test]
fn memory_status_snapshot_serializes_false_booleans_and_default_v2_fields_explicitly() {
    let mut snap = sample_status();
    snap.dream_enabled = false;
    snap.dream_require_l1_approval = false;
    snap.has_git_dir = false;
    snap.dream_pending_sessions = 0;
    snap.semantic = MemorySemanticStatus::default();
    snap.episodic_retention = MemoryEpisodicRetention::Days90;

    let encoded = assert_roundtrip_and_schema(&snap);
    assert_eq!(encoded.get("dreamEnabled"), Some(&json!(false)));
    assert_eq!(encoded.get("dreamRequireL1Approval"), Some(&json!(false)));
    assert_eq!(encoded.get("hasGitDir"), Some(&json!(false)));
    assert_eq!(encoded.get("dreamPendingSessions"), Some(&json!(0)));
    assert_eq!(encoded.get("episodicRetention"), Some(&json!("90d")));
    assert_eq!(
        encoded.get("semantic").and_then(|s| s.get("enabled")),
        Some(&json!(false))
    );
    assert_eq!(
        encoded.get("semantic").and_then(|s| s.get("state")),
        Some(&json!("not_downloaded"))
    );
    assert!(encoded.get("pendingL1Approval").is_none());

    snap.dream_enabled = true;
    snap.dream_require_l1_approval = true;
    snap.has_git_dir = true;
    snap.pending_l1_approval = Some(MemoryPendingL1Approval {
        run_id: "dream-run-42".into(),
        at: "2026-12-02T10:00:00Z".into(),
        base_sha256: "abc123".into(),
        proposed_content: "# Global Operating Rules\n\n- Always run cargo check.\n".into(),
        unified_diff: "--- a/MEMORY.md\n+++ b/MEMORY.md\n+- Always run cargo check.\n".into(),
        path: Some("MEMORY.md".into()),
    });
    snap.tombstone_purge_progress = vec![MemoryTombstonePurgeProgress {
        tombstone_id: "tomb-1".into(),
        acked_devices: vec!["dev-mac-studio".into()],
        total_devices: 2,
        pending_devices: vec!["dev-laptop".into()],
    }];
    let encoded_true = assert_roundtrip_and_schema(&snap);
    assert_eq!(encoded_true.get("dreamEnabled"), Some(&json!(true)));
    assert_eq!(
        encoded_true.get("dreamRequireL1Approval"),
        Some(&json!(true))
    );
    assert_eq!(encoded_true.get("hasGitDir"), Some(&json!(true)));
    assert_eq!(
        encoded_true
            .get("pendingL1Approval")
            .and_then(|p| p.get("runId")),
        Some(&json!("dream-run-42"))
    );
    assert_eq!(
        encoded_true
            .get("tombstonePurgeProgress")
            .and_then(|arr| arr.as_array())
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("tombstoneId")),
        Some(&json!("tomb-1"))
    );

    let approve_frame = ClientFrame::MemoryApprovePendingL1 {
        req_id: "req-1".into(),
        client_request_id: "creq-1".into(),
        run_id: Some("dream-run-42".into()),
    };
    let approve_json = assert_roundtrip_and_schema(&approve_frame);
    assert_eq!(approve_json["type"], "memory_approve_pending_l1");

    let reject_frame = ClientFrame::MemoryRejectPendingL1 {
        req_id: "req-2".into(),
        client_request_id: "creq-2".into(),
        run_id: None,
    };
    let reject_json = assert_roundtrip_and_schema(&reject_frame);
    assert_eq!(reject_json["type"], "memory_reject_pending_l1");
    assert!(reject_json.get("runId").is_none());

    let action_res = MemoryPendingL1ActionResult {
        approved: true,
        applied: true,
        run_id: Some("dream-run-42".into()),
        revision: Some("sha256:deadbeef".into()),
    };
    assert_roundtrip_and_schema(&action_res);
}
