// discipline-allow: test-no-duplicate-sibling-file handoff_tests.rs exceeds the 1000-line ceiling so new pack_handoff RPC and staging tests live beside rpc.rs
use std::fs;
use std::path::{Path, PathBuf};

use super::handoff_tests::{capture_with, fixture, noise, write};
use super::rpc::{ProbeAnswer, WireHandoffChunk, handle_pack_handoff_rpc};
use super::*;
use serde_json::{Value, json};

#[tokio::test]
async fn failed_restore_preserves_staging_so_retry_succeeds() {
    let f = fixture();
    let data_dir = f.root.join("target-data");
    let roots = [f.dst.clone(), data_dir.join("worktrees")];
    write(&f.src.join("unsaved.txt"), b"preserve-me");
    let call = |action: &'static str, payload: Value| {
        handle_pack_handoff_rpc(&data_dir, &roots, action, "move-retry", Some(payload))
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
        let chunk = WireHandoffChunk::from_chunk(&chunk, probe.supports_base64);
        call("stage_chunk", json!({"manifest": manifest, "chunk": chunk}))
            .await
            .expect("chunk");
    }

    let staging_dir = staging_root(&data_dir).join(&manifest.handoff_id);
    assert!(staging_dir.exists(), "staging should exist after chunking");

    // Hold a workspace lease on the target path so restore_pack fails transiently with workspace_busy.
    let target_lease =
        crate::worktree::lease::try_lease(Path::new(&probe.worktree_dir)).expect("target lease");
    let restore = json!({
        "manifest": manifest, "destinationRepo": f.dst,
        "branch": "moved-retry", "worktreeDir": probe.worktree_dir,
    });
    let err = call("restore", restore.clone())
        .await
        .expect_err("leased target");
    assert_eq!(err.0, "workspace_busy");
    assert!(
        staging_dir.exists(),
        "staging must stay on disk when restore_pack fails so retry does not lose chunks"
    );

    // Release the lease and retry restore without re-uploading any chunks.
    drop(target_lease);
    let ok = call("restore", restore).await.expect("retry from staging");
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
fn wire_handoff_chunk_round_trips_compact_base64_and_legacy_hex() {
    let raw = noise(1024, 9);
    let chunk = HandoffChunk {
        handoff_id: uuid::Uuid::new_v4().to_string(),
        index: 0,
        sha256: sha256_hex(&raw),
        bytes: raw.clone(),
    };
    let modern = json!(WireHandoffChunk::from_chunk(&chunk, true));
    let legacy = json!(WireHandoffChunk::from_chunk(&chunk, false));
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(legacy["bytesHex"], hex);
    assert!(legacy.get("bytesBase64").is_none());
    assert!(modern.get("bytesHex").is_none());
    assert!(modern["bytesBase64"].as_str().unwrap().len() < hex.len());
    for encoded in [modern, legacy] {
        let wire: WireHandoffChunk = serde_json::from_value(encoded).unwrap();
        assert_eq!(wire.into_chunk().unwrap(), chunk);
    }
}

#[tokio::test]
async fn failed_receipt_write_keeps_chunks_and_replays_the_placed_worktree() {
    let f = fixture();
    let data = f.root.join("target-data");
    let roots = [f.src.clone(), f.dst.clone(), data.join("worktrees")];
    let call = |action: &'static str, payload: Value| {
        handle_pack_handoff_rpc(&data, &roots, action, "receipt", Some(payload))
    };
    write(&f.src.join("unsaved.txt"), b"once");
    let probe = call("probe", json!({"repoRoot": f.dst})).await.unwrap();
    let offer = call(
        "offer",
        json!({
            "repoRoot": f.src, "destinationHaves": probe["haves"], "chunkIndex": 0,
            "supportsBase64": true,
        }),
    )
    .await
    .unwrap();
    assert_eq!(offer["chunkCount"], 1);
    call("stage_chunk", offer.clone()).await.unwrap();
    let root = staging_root(&data);
    let receipts = root.join("receipts");
    // A missing parent on read, but create_dir_all cannot replace the dangling link.
    std::os::unix::fs::symlink(root.join("missing"), &receipts).unwrap();
    let payload = json!({
        "manifest": offer["manifest"], "destinationRepo": f.dst,
        "branch": "receipt", "worktreeDir": probe["worktreeDir"],
    });
    let first = call("restore", payload.clone()).await.unwrap();
    let dir = root.join(offer["manifest"]["handoffId"].as_str().unwrap());
    assert!(dir.join("chunk-00000").is_file());
    fs::remove_file(receipts).unwrap();
    let mut changed = payload.clone();
    changed["branch"] = json!("different");
    assert_eq!(
        call("restore", changed).await.unwrap_err().0,
        "invalid_handoff"
    );
    assert_eq!(call("restore", payload).await.unwrap(), first);
}

#[tokio::test]
async fn offer_advertises_base64_and_only_sends_it_to_opted_in_peers() {
    let f = fixture();
    write(&f.src.join("unsaved.txt"), b"offer");
    let roots = [f.src.clone(), f.dst.clone()];
    let probe = handle_pack_handoff_rpc(
        &f.root,
        &roots,
        "probe",
        "move",
        Some(json!({"repoRoot": f.dst})),
    )
    .await
    .unwrap();
    let mut request =
        json!({"repoRoot": f.src, "destinationHaves": probe["haves"], "chunkIndex": 0});
    for base64 in [false, true] {
        if base64 {
            request["supportsBase64"] = json!(true);
        }
        let offer =
            handle_pack_handoff_rpc(&f.root, &roots, "offer", "move", Some(request.clone()))
                .await
                .unwrap();
        let chunk = &offer["chunk"];
        assert_eq!(chunk.get("bytesHex").is_some(), !base64);
        assert_eq!(chunk.get("bytesBase64").is_some(), base64);
        assert_eq!(offer["supportsBase64"], true);
    }
}
