//! `BoardProjectorHandle` end to end: the wire crate's own board fixtures decoded in Rust, explicit refusals, typed
//! patches, and the board surface in the generated Swift and Kotlin bindings.

use camino::Utf8PathBuf;
use goat2_client_ffi::{
    BoardProjectorHandle, FfiBoardAttentionKind, FfiBoardAuthor, FfiBoardDeliveryState,
    FfiBoardEventKind, FfiBoardIgnoreReason, FfiBoardRejection, FfiBoardScope,
    MAX_BOARD_UPDATE_JSON_BYTES,
};
use serde_json::{Value, json};
use uniffi::{GenerateOptions, TargetLanguage};

const READ: &str =
    include_str!("../../goat2-contracts/tests/fixtures/board_read_result/basic.json");
const MEMBERS: &str =
    include_str!("../../goat2-contracts/tests/fixtures/board_members_result/basic.json");
const PLAN_READ: &str =
    include_str!("../../goat2-contracts/tests/fixtures/board_plan_read_result/basic.json");
const SUMMARY: &str = include_str!("../../goat2-contracts/tests/fixtures/board_summary/basic.json");
const UPDATE: &str = include_str!("../../goat2-contracts/tests/fixtures/board_update/basic.json");
const MEMBERSHIP: &str =
    include_str!("../../goat2-contracts/tests/fixtures/board_membership/basic.json");
const ACK: &str = include_str!("../../goat2-contracts/tests/fixtures/board_ack_result/basic.json");
const PLAN: &str = include_str!("../../goat2-contracts/tests/fixtures/board_plan/basic.json");

fn fixture(raw: &str) -> Value {
    serde_json::from_str(raw).expect("fixture JSON")
}

fn scope() -> FfiBoardScope {
    let read = fixture(READ);
    FfiBoardScope {
        account_generation: 1,
        environment_id: "env-1".into(),
        machine_id: "mac-1".into(),
        board_id: read["boardId"].as_str().expect("boardId").into(),
        epoch: read["epoch"].as_str().expect("epoch").into(),
    }
}

fn snapshot_json(last_read_seq: u64) -> String {
    json!({
        "read": fixture(READ),
        "members": fixture(MEMBERS),
        "plan": fixture(PLAN_READ),
        "summary": fixture(SUMMARY),
        "lastReadSeq": last_read_seq,
    })
    .to_string()
}

/// The fixture event moved to `seq` under a fresh id.
fn event_update(seq: u64, kind: &str) -> String {
    let mut update = fixture(UPDATE);
    update["event"]["seq"] = json!(seq);
    update["event"]["eventId"] = json!(format!("bev_{seq}"));
    update["event"]["kind"] = json!(kind);
    update["event"]["rootEventId"] = json!(format!("bev_{seq}"));
    update["event"]
        .as_object_mut()
        .expect("event object")
        .remove("replyTo");
    update.to_string()
}

fn receipt_update(event_id: &str, state: &str) -> String {
    let mut receipt = fixture(ACK)["receipt"].clone();
    receipt["eventId"] = json!(event_id);
    receipt["state"] = json!(state);
    json!({"type": "receipt", "boardId": scope().board_id, "receipt": receipt}).to_string()
}

#[test]
fn contract_fixtures_reset_into_a_full_typed_patch() {
    let handle = BoardProjectorHandle::new();
    let patch = handle
        .reset_snapshot_json(scope(), snapshot_json(13))
        .expect("reset");
    assert!(patch.full);
    assert_eq!(patch.scope, scope());
    assert_eq!(patch.events.len(), 1);
    let event = &patch.events[0];
    assert_eq!(event.seq, 14);
    assert_eq!(event.kind, FfiBoardEventKind::Answer);
    assert_eq!(
        event.author,
        FfiBoardAuthor::Member {
            member_id: "bmb_worker_1".into()
        }
    );
    assert_eq!(event.reply_to.as_deref(), Some("bev_1"));
    assert_eq!(event.attachment_ids, vec!["att_report_1".to_owned()]);
    assert_eq!(event.untrusted_source, None);
    assert_eq!(patch.members.len(), 1);
    assert_eq!(patch.members[0].thread_key, "thr_worker_1");
    assert_eq!(patch.outcomes.len(), 1);
    assert_eq!(patch.outcomes[0].id, "o1");
    let summary = &patch.summary;
    assert_eq!(summary.plan_revision, Some(3));
    assert_eq!(
        summary.goal.as_ref().map(|g| g.title.as_str()),
        Some("Ship the board")
    );
    assert_eq!(summary.owner_thread_id.as_deref(), Some("thr_owner_1"));
    assert_eq!(summary.high_water_seq, 14);
    assert_eq!(summary.frozen_new_after_seq, Some(13));
    assert_eq!(summary.unread_count, 1);
    // The member list was fetched, so the count is the list's, not the summary's 6.
    assert_eq!(summary.active_count, 1);
    assert_eq!(handle.scope_count().expect("count"), 1);
}

#[test]
fn board_update_fixtures_apply_with_explicit_ignores_and_refusals() {
    let handle = BoardProjectorHandle::new();
    let base = handle
        .reset_snapshot_json(scope(), snapshot_json(0))
        .expect("reset")
        .revision;

    // The fixture event itself is already held.
    let duplicate = handle
        .apply_update_json(scope(), UPDATE.to_owned())
        .expect("duplicate");
    assert!(!duplicate.applied);
    assert_eq!(
        duplicate.ignored,
        Some(FfiBoardIgnoreReason::DuplicateEvent)
    );
    assert_eq!(duplicate.revision, base);

    let ask = handle
        .apply_update_json(scope(), event_update(15, "ask"))
        .expect("ask");
    assert!(ask.applied);
    assert_eq!(
        handle.apply_update_json(scope(), event_update(17, "progress")),
        Err(FfiBoardRejection::RevisionGap {
            expected: 16,
            got: 17
        })
    );
    let mut other_epoch: Value = serde_json::from_str(&event_update(16, "progress")).expect("json");
    other_epoch["event"]["epoch"] = json!("epoch-next");
    assert!(matches!(
        handle.apply_update_json(scope(), other_epoch.to_string()),
        Err(FfiBoardRejection::EpochMismatch { .. })
    ));

    // Receipts: read keeps the ask in attention, a regression is ignored, resolved clears it.
    let read = handle
        .apply_update_json(scope(), receipt_update("bev_15", "read"))
        .expect("read");
    assert!(read.applied);
    let patch = handle
        .drain_patch(scope(), base)
        .expect("drain")
        .expect("patch");
    assert!(!patch.full);
    assert_eq!(
        patch.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![15]
    );
    assert_eq!(patch.attention.len(), 1);
    assert_eq!(patch.attention[0].highest, FfiBoardAttentionKind::Ask);
    assert_eq!(patch.receipts[0].state, FfiBoardDeliveryState::Read);
    let back = handle
        .apply_update_json(scope(), receipt_update("bev_15", "accepted"))
        .expect("regressive");
    assert_eq!(back.ignored, Some(FfiBoardIgnoreReason::RegressiveReceipt));
    handle
        .apply_update_json(scope(), receipt_update("bev_15", "resolved"))
        .expect("resolved");
    let patch = handle
        .drain_patch(scope(), patch.revision)
        .expect("drain")
        .expect("patch");
    assert_eq!(patch.removed_attention_root_ids, vec!["bev_15".to_owned()]);

    // Plan: the held revision is stale, the next one lands.
    let plan = fixture(PLAN);
    let stale = handle
        .apply_update_json(scope(), json!({"type": "plan", "plan": plan}).to_string())
        .expect("stale plan");
    assert_eq!(stale.ignored, Some(FfiBoardIgnoreReason::StalePlan));
    let mut next = plan;
    next["revision"] = json!(4);
    next["outcomes"] = json!([{"id": "o1", "text": "Store survives a crash."}, {"id": "o2", "text": "Phone shows it."}]);
    handle
        .apply_update_json(scope(), json!({"type": "plan", "plan": next}).to_string())
        .expect("plan");
    // Member: the fixture membership is the held one; an older generation is ignored.
    let same = handle
        .apply_update_json(
            scope(),
            json!({"type": "member", "membership": fixture(MEMBERSHIP)}).to_string(),
        )
        .expect("same member");
    assert_eq!(same.ignored, Some(FfiBoardIgnoreReason::Unchanged));
    let mut older = fixture(MEMBERSHIP);
    older["membershipGeneration"] = json!(1);
    let older = handle
        .apply_update_json(
            scope(),
            json!({"type": "member", "membership": older}).to_string(),
        )
        .expect("older member");
    assert_eq!(older.ignored, Some(FfiBoardIgnoreReason::StaleMembership));
    // Summary: read-only flips the header.
    let mut summary = fixture(SUMMARY);
    summary["readOnly"] = json!(true);
    handle
        .apply_update_json(
            scope(),
            json!({"type": "summary", "summary": summary}).to_string(),
        )
        .expect("summary");
    let patch = handle
        .drain_patch(scope(), patch.revision)
        .expect("drain")
        .expect("patch");
    assert_eq!(
        patch
            .outcomes
            .iter()
            .map(|o| o.id.as_str())
            .collect::<Vec<_>>(),
        vec!["o2"]
    );
    assert!(patch.summary.read_only);
    assert_eq!(patch.summary.plan_revision, Some(4));
}

#[test]
fn reading_and_scope_lifecycle_through_the_handle() {
    let handle = BoardProjectorHandle::new();
    let base = handle
        .reset_snapshot_json(scope(), snapshot_json(0))
        .expect("reset")
        .revision;
    for seq in 15..=20 {
        handle
            .apply_update_json(scope(), event_update(seq, "progress"))
            .expect("live");
    }
    assert_eq!(handle.mark_read(scope(), 18), Ok(true));
    assert_eq!(handle.mark_read(scope(), 16), Ok(false));
    let patch = handle
        .drain_patch(scope(), base)
        .expect("drain")
        .expect("patch");
    assert_eq!(patch.summary.last_read_seq, 18);
    assert_eq!(patch.summary.frozen_new_after_seq, Some(0));
    assert_eq!(handle.drain_patch(scope(), patch.revision), Ok(None));
    assert_eq!(handle.revision(scope()), Ok(Some(patch.revision)));

    assert_eq!(handle.remove_scope(scope()), Ok(true));
    assert_eq!(handle.remove_scope(scope()), Ok(false));
    assert_eq!(handle.revision(scope()), Ok(None));
    assert_eq!(
        handle.drain_patch(scope(), patch.revision),
        Err(FfiBoardRejection::ScopeNotAttached)
    );
    assert_eq!(
        handle.mark_read(scope(), 1),
        Err(FfiBoardRejection::ScopeNotAttached)
    );
    assert_eq!(
        handle.apply_update_json(scope(), UPDATE.to_owned()),
        Err(FfiBoardRejection::ScopeNotAttached)
    );
}

#[test]
fn malformed_oversized_and_mismatched_json_is_refused_before_any_change() {
    let handle = BoardProjectorHandle::new();
    let base = handle
        .reset_snapshot_json(scope(), snapshot_json(0))
        .expect("reset")
        .revision;

    fn refused<T: std::fmt::Debug>(result: Result<T, FfiBoardRejection>) -> String {
        match result {
            Err(FfiBoardRejection::InvalidJson { reason }) => reason,
            other => panic!("expected InvalidJson, got {other:?}"),
        }
    }
    let reason = refused(handle.apply_update_json(scope(), "{not json".into()));
    assert!(reason.starts_with("malformed JSON"), "{reason}");
    let reason = refused(handle.apply_update_json(scope(), json!({"type": "vote"}).to_string()));
    assert!(
        !reason.contains("vote"),
        "values stay out of errors: {reason}"
    );
    // A secret-looking value of the wrong type is not echoed.
    let mut wrong = fixture(UPDATE);
    wrong["event"]["seq"] = json!("sk-private-value");
    let reason = refused(handle.apply_update_json(scope(), wrong.to_string()));
    assert!(!reason.contains("sk-private-value"), "{reason}");
    // The snapshot wrapper is strict.
    let mut extra: Value = serde_json::from_str(&snapshot_json(0)).expect("json");
    extra["unexpected"] = json!(1);
    let reason = refused(handle.reset_snapshot_json(scope(), extra.to_string()));
    assert!(reason.contains("unknown field"), "{reason}");
    // A field name is data too: it is not echoed.
    let mut keyed: Value = serde_json::from_str(&snapshot_json(0)).expect("json");
    keyed["sk-private-key-name"] = json!(1);
    let reason = refused(handle.reset_snapshot_json(scope(), keyed.to_string()));
    assert!(!reason.contains("sk-private-key-name"), "{reason}");
    let reason = refused(handle.reset_snapshot_json(scope(), json!({}).to_string()));
    assert!(reason.contains("missing field"), "{reason}");

    let oversized = " ".repeat(MAX_BOARD_UPDATE_JSON_BYTES + 1);
    assert_eq!(
        handle.apply_update_json(scope(), oversized),
        Err(FfiBoardRejection::PayloadTooLarge {
            bytes: MAX_BOARD_UPDATE_JSON_BYTES as u64 + 1,
            max: MAX_BOARD_UPDATE_JSON_BYTES as u64
        })
    );
    let mut other_members: Value = serde_json::from_str(&snapshot_json(0)).expect("json");
    other_members["members"]["boardId"] = json!("brd_thr_else");
    assert!(matches!(
        handle.reset_snapshot_json(scope(), other_members.to_string()),
        Err(FfiBoardRejection::BoardMismatch { .. })
    ));
    assert_eq!(handle.revision(scope()), Ok(Some(base)));
}

fn cdylib() -> Utf8PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    let deps = exe.parent().expect("deps folder");
    let name = if cfg!(target_os = "macos") {
        "libgoat2_client_ffi.dylib"
    } else if cfg!(windows) {
        "goat2_client_ffi.dll"
    } else {
        "libgoat2_client_ffi.so"
    };
    Utf8PathBuf::from_path_buf(deps.join(name)).expect("UTF-8 target path")
}

#[test]
fn swift_and_kotlin_bindings_carry_the_board_surface() {
    let dir = tempfile::tempdir().expect("temp dir");
    let out = Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("UTF-8 temp path");
    let library = cdylib();
    assert!(library.is_file(), "cargo test builds {library}");
    uniffi::generate(GenerateOptions {
        languages: vec![TargetLanguage::Swift, TargetLanguage::Kotlin],
        source: library,
        out_dir: out.clone(),
        format: false,
        crate_filter: Some("goat2_client_ffi".to_owned()),
        metadata_no_deps: true,
        features: Vec::new(),
        all_features: false,
        no_default_features: false,
        target: None,
        config_override: None,
    })
    .expect("bindings generate");
    let swift = std::fs::read_to_string(out.join("GoatClientCore.swift")).expect("Swift");
    for symbol in [
        "open class BoardProjectorHandle: BoardProjectorHandleProtocol, @unchecked Sendable",
        "func resetSnapshotJson(scope: FfiBoardScope, snapshotJson: String) throws  -> FfiBoardPatch",
        "func applyUpdateJson(scope: FfiBoardScope, updateJson: String) throws  -> FfiBoardApplyResult",
        "func drainPatch(scope: FfiBoardScope, fromRevision: UInt64) throws  -> FfiBoardPatch?",
        "func markRead(scope: FfiBoardScope, seq: UInt64) throws  -> Bool",
        "func removeScope(scope: FfiBoardScope) throws  -> Bool",
        "public struct FfiBoardScope",
        "public struct FfiBoardPatch",
        "public struct FfiBoardChannelRow",
        "public struct FfiBoardSummary",
        "public struct FfiBoardOutcome",
        "public struct FfiBoardAttentionItem",
        "public struct FfiBoardEventRow",
        "public struct FfiBoardMemberRow",
        "public struct FfiBoardApplyResult",
        "enum FfiBoardRejection: Swift.Error",
        "case RevisionGap(expected: UInt64, got: UInt64",
        "case StaleMembershipGeneration(memberId: String, current: UInt64, got: UInt64",
        "case other(name: String",
    ] {
        assert!(swift.contains(symbol), "Swift bindings lack {symbol:?}");
    }
    let kotlin =
        std::fs::read_to_string(out.join("expo/modules/goatpenrs/core/goat_client_core.kt"))
            .expect("Kotlin");
    for symbol in [
        "open class BoardProjectorHandle: Disposable, AutoCloseable, BoardProjectorHandleInterface",
        "fun `resetSnapshotJson`(`scope`: FfiBoardScope, `snapshotJson`: kotlin.String): FfiBoardPatch",
        "fun `applyUpdateJson`(`scope`: FfiBoardScope, `updateJson`: kotlin.String): FfiBoardApplyResult",
        "fun `drainPatch`(`scope`: FfiBoardScope, `fromRevision`: kotlin.ULong): FfiBoardPatch?",
        "data class FfiBoardPatch",
        "data class FfiBoardChannelRow",
        "sealed class FfiBoardRejection",
    ] {
        assert!(kotlin.contains(symbol), "Kotlin bindings lack {symbol:?}");
    }
}

#[test]
fn a_resync_update_refuses_with_its_cursor_details_and_leaves_the_scope_unchanged() {
    let handle = BoardProjectorHandle::new();
    let base = handle
        .reset_snapshot_json(scope(), snapshot_json(0))
        .expect("reset")
        .revision;
    let resync = include_str!("../../goat2-contracts/tests/fixtures/board_update/resync.json");
    assert_eq!(
        handle.apply_update_json(scope(), resync.to_owned()),
        Err(FfiBoardRejection::ResyncRequired {
            code: "cursor_expired".into(),
            retained_from_seq: Some(40),
            current_epoch: None,
        })
    );
    assert_eq!(handle.revision(scope()).expect("revision"), Some(base));

    let mut epoch: Value = serde_json::from_str(resync).expect("json");
    epoch["error"] =
        json!({"code": "epoch_mismatch", "message": "replaced", "currentEpoch": "epoch-next"});
    assert!(matches!(
        handle.apply_update_json(scope(), epoch.to_string()),
        Err(FfiBoardRejection::ResyncRequired { code, current_epoch: Some(next), .. })
            if code == "epoch_mismatch" && next == "epoch-next"
    ));
    let mut other: Value = serde_json::from_str(resync).expect("json");
    other["boardId"] = json!("brd_thr_other");
    assert!(matches!(
        handle.apply_update_json(scope(), other.to_string()),
        Err(FfiBoardRejection::BoardMismatch { .. })
    ));
}

#[test]
fn channel_snapshot_and_removal_cross_the_ffi() {
    let handle = BoardProjectorHandle::new();
    let mut input = fixture(&snapshot_json(13));
    input["channels"] = json!([{"name":"release","createdAt":"now","archived":false,"subscribers":["bmb_worker_1"]}]);
    input["summary"]["channelsRevision"] = json!(4);
    input["read"]["events"][0]["channel"] = json!("release");
    input["read"]["events"][0]["outcomeId"] = json!("o1");
    input["members"]["members"][0]["alias"] = json!("builder");
    input["members"]["members"][0]["hostName"] = json!("machine");
    input["members"]["members"][0]["status"] = json!("working");
    input["plan"]["plan"]["outcomes"][0]["members"] = json!(["@builder"]);
    let first = handle
        .reset_snapshot_json(scope(), input.to_string())
        .unwrap();
    assert_eq!(first.channels[0].unread_count, 1);
    assert_eq!(first.outcomes[0].host_names, ["machine"]);
    assert_eq!(first.outcomes[0].status, "working");
    assert_eq!(first.outcomes[0].latest_seq, Some(14));
    assert_eq!(first.summary.channels_revision, 4);
    handle
        .apply_update_json(
            scope(),
            json!({"type":"channels","boardId":scope().board_id,"revision":5,"channels":[]})
                .to_string(),
        )
        .unwrap();
    let delta = handle
        .drain_patch(scope(), first.revision)
        .unwrap()
        .unwrap();
    assert_eq!(delta.removed_channel_names, ["release"]);
}
