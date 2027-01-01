// discipline-allow: test-no-duplicate-sibling-file handoff_tests.rs exceeds the 1000-line ceiling so new pack_handoff RPC and staging tests live beside rpc.rs
use std::fs;
use std::path::{Path, PathBuf};

use super::handoff_tests::{capture_with, fixture, noise, write};
use super::*;

#[tokio::test]
async fn failed_restore_preserves_staging_so_retry_succeeds() {
    use super::rpc::{ProbeAnswer, WireHandoffChunk, handle_pack_handoff_rpc};
    use serde_json::{Value, json};

    let f = fixture();
    let data_dir = f.root.join("target-data");
    let roots = [f.dst.clone(), data_dir.join("worktrees")];
    write(&f.src.join("unsaved.txt"), b"preserve-me");
    let call = |action: &'static str, payload: Value| {
        let (data_dir, roots) = (data_dir.clone(), roots.clone());
        async move {
            handle_pack_handoff_rpc(&data_dir, &roots, action, "move-retry", Some(payload)).await
        }
    };
    let probe: ProbeAnswer = serde_json::from_value(
        call("probe", json!({"repoRoot": f.dst}))
            .await
            .expect("probe"),
    )
    .unwrap();
    let offer = capture_with(&f, &probe.haves).await.expect("capture");
    let manifest = offer.manifest().clone();
    for index in 0..manifest.chunk_count() {
        let chunk = offer.chunk(u32::try_from(index).unwrap()).unwrap();
        let chunk = WireHandoffChunk::from_chunk(&chunk);
        call("stage_chunk", json!({"manifest": manifest, "chunk": chunk}))
            .await
            .expect("chunk");
    }

    let staging_dir = staging_root(&data_dir).join(&manifest.handoff_id);
    assert!(staging_dir.exists(), "staging should exist after chunking");

    // Hold a workspace lease on the target path so restore_pack fails transiently with workspace_busy.
    let target_lease =
        crate::worktree::lease::try_lease(Path::new(&probe.worktree_dir)).expect("target lease");
    let err = call(
        "restore",
        json!({
            "manifest": manifest,
            "destinationRepo": f.dst,
            "branch": "moved-retry",
            "worktreeDir": probe.worktree_dir,
        }),
    )
    .await
    .expect_err("restore while target is leased must fail");
    assert_eq!(err.0, "workspace_busy");
    assert!(
        staging_dir.exists(),
        "staging must stay on disk when restore_pack fails so retry does not lose chunks"
    );

    // Release the lease and retry restore without re-uploading any chunks.
    drop(target_lease);
    let ok = call(
        "restore",
        json!({
            "manifest": manifest,
            "destinationRepo": f.dst,
            "branch": "moved-retry",
            "worktreeDir": probe.worktree_dir,
        }),
    )
    .await
    .expect("retry restore after transient failure must succeed from intact staging");
    let placed = PathBuf::from(ok["worktree"].as_str().unwrap());
    assert_eq!(
        fs::read(placed.join("unsaved.txt")).unwrap(),
        b"preserve-me"
    );
    assert!(
        !staging_dir.exists(),
        "staging should be removed after restore_pack succeeds"
    );
}

#[test]
fn wire_handoff_chunk_uses_base64_not_hex_and_decodes_legacy_hex() {
    use super::rpc::WireHandoffChunk;
    use serde_json::json;

    let raw = noise(1024, 9);
    let chunk = HandoffChunk {
        handoff_id: uuid::Uuid::new_v4().to_string(),
        index: 0,
        sha256: sha256_hex(&raw),
        bytes: raw.clone(),
    };
    let wire = WireHandoffChunk::from_chunk(&chunk);
    let encoded = serde_json::to_value(&wire).expect("serialize wire chunk");
    let b64 = encoded
        .get("bytesBase64")
        .and_then(|v| v.as_str())
        .expect("WireHandoffChunk must encode bytesBase64 instead of 2x bytesHex");
    assert!(
        encoded.get("bytesHex").is_none(),
        "WireHandoffChunk must omit legacy bytesHex when encoding bytesBase64"
    );
    assert!(
        b64.len() < raw.len() * 2,
        "base64 ({}) must be strictly smaller than 2x hex ({})",
        b64.len(),
        raw.len() * 2
    );
    let decoded = wire.into_chunk().expect("decode base64 chunk");
    assert_eq!(decoded, chunk);

    // Backwards compatibility: legacy peers sending bytesHex still decode cleanly.
    let hex_str: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let legacy: WireHandoffChunk = serde_json::from_value(json!({
        "handoffId": chunk.handoff_id,
        "index": chunk.index,
        "sha256": chunk.sha256,
        "bytesHex": hex_str,
    }))
    .expect("deserialize legacy bytesHex");
    assert_eq!(legacy.into_chunk().expect("decode legacy hex"), chunk);
}
