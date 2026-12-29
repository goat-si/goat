use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_contracts::ClientFrame;

use super::*;

fn art_id(ch: char) -> String {
    format!("art_{}", ch.to_string().repeat(32))
}

fn artv_id(ch: char) -> String {
    format!("artv_{}", ch.to_string().repeat(32))
}

#[test]
fn ffi_handle_live_invalidation_cache_and_conflict_flow() {
    let handle = ArtifactStoreHandle::new();
    let env = "env-mac-studio".to_owned();
    let aid = art_id('a');
    assert_eq!(handle.epoch_for_environment(env.clone()).expect("epoch"), 0);

    let list_json = serde_json::json!([{
        "artifactId": aid, "title": "Plan", "kind": "markdown",
        "latestVersion": 2, "latestVersionId": artv_id('2'),
        "pinnedCount": 1, "createdAtMs": 1000, "updatedAtMs": 2000
    }])
    .to_string();
    let list_env = handle
        .apply_list_snapshot_json(env.clone(), list_json, true, 2000)
        .expect("list snapshot");
    assert_eq!((list_env.schema_version, list_env.epoch), (1, 1));

    let conflict = handle
        .build_update_frame(
            env.clone(),
            "req-1".into(),
            "cr-1".into(),
            serde_json::json!({"artifactId": aid, "expectedVersion": 1, "text": "# stale"})
                .to_string(),
        )
        .expect_err("expected conflict");
    assert_eq!(
        conflict,
        FfiArtifactError::VersionConflict {
            artifact_id: aid.clone(),
            expected_version: 1,
            actual_version: 2,
        }
    );

    let changed = handle
        .apply_artifact_changed_event(
            env.clone(),
            serde_json::json!({
                "type": "artifact_updated", "subId": "artifacts",
                "artifact": {
                    "artifactId": aid, "title": "Plan v3", "kind": "markdown",
                    "latestVersion": 3, "latestVersionId": artv_id('3'),
                    "pinnedCount": 1, "createdAtMs": 1000, "updatedAtMs": 3000
                }
            })
            .to_string(),
            3000,
        )
        .expect("changed event");
    assert_eq!(changed.epoch, 2);

    assert!(
        handle
            .put_text(
                env.clone(),
                aid.clone(),
                artv_id('3'),
                "sha3".into(),
                "line1\n한글테스트\nline3".into(),
                3001,
            )
            .expect("put text")
    );
    let page_env = handle
        .slice_cached_text_envelope(
            env.clone(),
            aid.clone(),
            artv_id('3'),
            "sha3".into(),
            serde_json::json!({"startLine": 2, "startByte": 0, "endLine": 2, "maxBytes": 64})
                .to_string(),
        )
        .expect("slice")
        .expect("cached hit");
    let page_val: serde_json::Value = serde_json::from_str(&page_env.payload_json).expect("json");
    assert_eq!(page_val["text"], "한글테스트");

    let pin_frame = handle
        .build_pin_frame(
            "req-pin".into(),
            "cr-pin".into(),
            serde_json::json!({"artifactId": aid, "version": 3, "pinned": true}).to_string(),
        )
        .expect("pin frame");
    let _: ClientFrame = serde_json::from_str(&pin_frame.payload_json).expect("valid ClientFrame");
    assert!(pin_frame.phone_allowed);

    let paged = handle
        .build_paged_read_rpc(
            "cr-read".into(),
            serde_json::json!({"artifactId": aid, "startLine": 1, "startByte": 0, "maxBytes": 4096})
                .to_string(),
        )
        .expect("paged read");
    assert_eq!(paged.method, "artifact.read");
}

#[test]
fn ffi_free_helpers_export_spec_and_wire_validator() {
    let defaults = artifact_default_cache_limits();
    assert_eq!(
        (defaults.max_details_per_env, defaults.max_texts_per_env),
        (32, 16)
    );

    let spec = artifact_resolve_export_spec("Q4 / Launch".into(), "chart_json".into());
    assert_eq!(
        (spec.filename.as_str(), spec.mime_type.as_str()),
        ("Q4_Launch.json", "application/json")
    );

    let ok = artifact_validate_wire_frame(
        serde_json::json!({"type": "artifact_list", "reqId": "r1", "clientRequestId": "c1", "limit": 25})
            .to_string(),
        true,
    )
    .expect("valid phone frame");
    assert!(ok.phone_allowed);
}

#[test]
fn offline_copy_survives_a_restart_and_a_removed_host() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("s.sqlite").to_string_lossy().into_owned();
    let shell = || {
        let config = crate::cache_shell_ffi::types::default_cache_shell_config();
        CacheShellHandle::new(path.clone(), config).expect("shell")
    };
    let json = |envelope: FfiArtifactEnvelope| {
        serde_json::from_str::<serde_json::Value>(&envelope.payload_json).expect("json")
    };
    let (env, aid, now) = ("env-1".to_owned(), art_id('a'), 1_000);
    let artifact = serde_json::json!({
        "artifactId": aid, "title": "Plan", "kind": "markdown", "latestVersion": 1,
        "latestVersionId": artv_id('1'), "versionCount": 1, "createdAtMs": 1, "updatedAtMs": 2
    });
    let read = |handle: &ArtifactStoreHandle| {
        let text =
            handle.read_text_through(env.clone(), aid.clone(), artv_id('1'), "sha".into(), now);
        json(text.expect("text"))
    };
    let first = shell();
    let handle = ArtifactStoreHandle::new();
    let list = serde_json::json!([artifact]).to_string();
    handle
        .apply_list_snapshot_json(env.clone(), list, true, now)
        .expect("list");
    handle
        .attach_shell_cache(Arc::clone(&first))
        .expect("attach");
    let detail = serde_json::json!({ "artifact": artifact, "versions": [] }).to_string();
    handle
        .apply_detail_snapshot_json(env.clone(), detail, now)
        .expect("detail");
    let put = |handle: &ArtifactStoreHandle| {
        handle.put_text(
            env.clone(),
            aid.clone(),
            artv_id('1'),
            "sha".into(),
            "body".into(),
            now,
        )
    };
    assert_eq!(put(&handle), Ok(true));
    first.shutdown();
    let second = shell();
    let handle =
        ArtifactStoreHandle::open_with_shell_cache(Arc::clone(&second), None).expect("open");
    let listed = json(handle.read_list_through(env.clone(), now).expect("list"));
    assert_eq!(listed["tier"], "persistent");
    assert_eq!(listed["value"][0]["title"], "Plan");
    let detail = handle.read_detail_through(env.clone(), aid.clone(), now);
    assert_eq!(json(detail.expect("detail"))["tier"], "persistent");
    assert_eq!(read(&handle)["value"], "body");
    assert_eq!(read(&handle)["tier"], "memory");

    second.shutdown();
    let refused = handle.retire_environment(env.clone());
    assert!(matches!(refused, Err(FfiArtifactError::Persistence { .. })));
    assert_eq!(read(&handle)["tier"], "miss");
    let status = json(handle.cache_status(env.clone()).expect("status"));
    assert_eq!(status["retired"], true);
    assert_eq!(status["deletePending"], true);
    // Back in the foreground the delete goes through, and a late reply is dropped.
    let third = shell();
    handle
        .attach_shell_cache(Arc::clone(&third))
        .expect("attach");
    handle.reopen_environment(env.clone()).expect("reopen");
    handle.retire_environment(env.clone()).expect("retire");
    assert_eq!(put(&handle), Ok(false));
    third.shutdown();
    let handle = ArtifactStoreHandle::open_with_shell_cache(shell(), None).expect("open");
    let listed = handle.read_list_through(env.clone(), now);
    assert_eq!(json(listed.expect("list"))["tier"], "miss");
}

#[test]
fn poisoned_handle_fails_closed() {
    let handle = ArtifactStoreHandle::new();
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _guard = handle.state.lock();
        panic!("intentional test poison");
    }));
    assert_eq!(
        handle.epoch_for_environment("env-1".into()),
        Err(FfiArtifactError::Poisoned)
    );
}
