use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use tempfile::tempdir;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::metered::{
    OS_METERED_PROBE_TIMEOUT, finish_metered_probe, run_metered_probe, spawn_metered_probe,
};
use super::metered::{
    parse_linux_nm_metered_output, parse_macos_default_interface, parse_macos_ifconfig_metered,
    parse_windows_netsh_metered, parse_windows_wlan_profile,
};
use super::*;

mod support;
use self::support::{
    FakeInferenceBackend, MockArtifactData, MockByteSource, SlowInferenceBackend,
    build_test_manifest,
};

#[test]
fn manifest_validation_rejects_traversal_bad_hash_non_https_zero_size_and_duplicates() {
    assert!(BekkoModelManifest::default_manifest().validate().is_ok());

    let base = build_test_manifest(b"onnx", b"tok", b"mit");
    assert!(base.validate().is_ok());

    // Path traversal filename
    let mut bad_path = base.clone();
    bad_path.artifacts[0].filename = "../escape.onnx".to_owned();
    assert!(matches!(
        bad_path.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));

    // Path traversal revision
    let mut bad_rev = base.clone();
    bad_rev.revision = "../bad".to_owned();
    assert!(matches!(
        bad_rev.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));

    // Non-64-hex sha256
    let mut bad_sha = base.clone();
    bad_sha.artifacts[0].sha256 = "not-a-sha256".to_owned();
    assert!(matches!(
        bad_sha.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));

    // Non-HTTPS URL
    let mut bad_url = base.clone();
    bad_url.artifacts[0].url = "http://example.test/model.onnx".to_owned();
    assert!(matches!(
        bad_url.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));

    // Zero size
    let mut bad_size = base.clone();
    bad_size.artifacts[0].size_bytes = 0;
    assert!(matches!(
        bad_size.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));

    // Duplicate filename
    let mut dup = base;
    dup.artifacts[1].filename = dup.artifacts[0].filename.clone();
    assert!(matches!(
        dup.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));
}

#[tokio::test]
async fn full_download_verifies_sha256_and_second_call_is_already_installed_idempotent() {
    let dir = tempdir().unwrap();
    let model_bytes = vec![0x42u8; 32 * 1024];
    let tok_bytes = b"{\"version\":\"1.0\"}".to_vec();
    let notice_bytes = b"MIT License".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes.clone(),
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes.clone(),
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes.clone(),
            fail_after_first_open: None,
        },
    );

    let source = Arc::new(MockByteSource::new(files));
    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest.clone(),
        source.clone(),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );

    assert_eq!(
        mgr.model_dir(),
        dir.path()
            .join("models")
            .join("bekko-embedding-v1-a8m")
            .join(BEKKO_DEFAULT_REVISION)
    );
    assert_eq!(mgr.status().state, MemorySemanticState::NotDownloaded);

    let (_tx, rx1) = watch::channel(false);
    let first = mgr.ensure_downloaded(rx1, false).await.unwrap();
    assert!(matches!(
        first,
        BekkoInstallOutcome::Downloaded {
            resumed_from_bytes: 0,
            ..
        }
    ));
    assert_eq!(source.calls(), 3);
    assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(mgr.status().download_percent, Some(100));

    // Second call must hit AlreadyInstalled with zero additional HTTP calls.
    let (_tx2, rx2) = watch::channel(false);
    let second = mgr.ensure_downloaded(rx2, false).await.unwrap();
    assert!(matches!(
        second,
        BekkoInstallOutcome::AlreadyInstalled { .. }
    ));
    assert_eq!(source.calls(), 3);

    // Without an ONNX inference backend, verified artifacts alone never claim ReadyWarm:
    // prewarm reports the Exact + FTS5 fallback with an explicit reason.
    let cold = mgr.prewarm();
    assert_eq!(cold.state, MemorySemanticState::FallbackFtsOnly);
    assert_eq!(cold.ram_bytes, 0);
    assert!(cold.error.as_deref().is_some_and(|e| e.contains("backend")));
    assert!(!mgr.is_vector_ready());
    assert!(mgr.with_ready_embedder(|e| e.is_none()));

    // With a backend attached, prewarm loads the verified artifacts and turns ReadyWarm.
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    let warm = mgr.prewarm();
    assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
    assert_eq!(warm.ram_bytes, BEKKO_ESTIMATED_RAM_BYTES);
    assert!(mgr.is_vector_ready());
    assert!(mgr.with_ready_embedder(|e| e.is_some_and(|e| e.is_ready())));
}

#[tokio::test]
async fn interrupted_download_preserves_part_and_resumes_over_http_range() {
    let dir = tempdir().unwrap();
    let model_bytes: Vec<u8> = (0..(40 * 1024)).map(|i| (i % 251) as u8).collect();
    let tok_bytes = b"{\"tok\":true}".to_vec();
    let notice_bytes = b"MIT".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes.clone(),
            fail_after_first_open: Some(12 * 1024),
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes,
            fail_after_first_open: None,
        },
    );

    let source = Arc::new(MockByteSource::new(files));
    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest.clone(),
        source.clone(),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );

    // First attempt drops after 12 KiB -> SizeMismatch, `.part` preserved.
    let err = mgr.download().await.unwrap_err();
    assert!(matches!(
        err,
        BekkoDownloadError::SizeMismatch { actual: 12288, .. }
    ));
    let part_path = mgr.artifact_part_path(&manifest.artifacts[0]).unwrap();
    assert!(part_path.exists());
    assert_eq!(std::fs::metadata(&part_path).unwrap().len(), 12 * 1024);

    // Second attempt resumes from byte 12288 via Range and completes cleanly.
    let (_tx, rx) = watch::channel(false);
    let resumed = mgr.ensure_downloaded(rx, false).await.unwrap();
    assert!(matches!(
        resumed,
        BekkoInstallOutcome::Downloaded {
            resumed_from_bytes: 12288,
            ..
        }
    ));
    let ranges = source.ranges();
    assert!(
        ranges
            .iter()
            .any(|(url, start)| url == &manifest.artifacts[0].url && *start == 12 * 1024),
        "expected resume Range request at 12288, got {ranges:?}"
    );
    assert!(!part_path.exists(), ".part must be promoted on completion");
    assert_eq!(
        std::fs::read(mgr.artifact_final_path(&manifest.artifacts[0]).unwrap()).unwrap(),
        model_bytes
    );
}

#[tokio::test]
async fn corrupted_checksum_deletes_part_and_never_promotes() {
    let dir = tempdir().unwrap();
    let good_bytes = b"expected-onnx-payload".to_vec();
    let corrupt_bytes = b"CORRUPTED-onnx-payloa".to_vec();
    assert_eq!(good_bytes.len(), corrupt_bytes.len());

    let manifest = BekkoModelManifest {
        model_id: BEKKO_MODEL_ID.to_owned(),
        revision: BEKKO_DEFAULT_REVISION.to_owned(),
        license: BEKKO_LICENSE.to_owned(),
        artifacts: vec![BekkoArtifactSpec {
            filename: "model_quantized.onnx".to_owned(),
            url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
            sha256: sha256_hex(&good_bytes),
            size_bytes: good_bytes.len() as u64,
        }],
    };

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: corrupt_bytes,
            fail_after_first_open: None,
        },
    );
    let source = Arc::new(MockByteSource::new(files));
    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest.clone(),
        source,
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );

    let err = mgr.download().await.unwrap_err();
    assert!(matches!(err, BekkoDownloadError::ChecksumMismatch { .. }));
    assert_eq!(mgr.status().state, MemorySemanticState::Error);
    assert!(
        !mgr.artifact_part_path(&manifest.artifacts[0])
            .unwrap()
            .exists()
    );
    assert!(
        !mgr.artifact_final_path(&manifest.artifacts[0])
            .unwrap()
            .exists()
    );
}

#[tokio::test]
async fn proxy_offline_and_metered_errors_surface_cleanly() {
    let dir = tempdir().unwrap();
    let manifest = build_test_manifest(b"a", b"b", b"c");

    // Proxy error surfaces Error state with clear message.
    let proxy_source = Arc::new(MockByteSource::failing(|| {
        BekkoDownloadError::ProxyError("HTTP 407 Proxy Authentication Required".to_owned())
    }));
    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest.clone(),
        proxy_source,
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    let err = mgr.download().await.unwrap_err();
    assert!(matches!(err, BekkoDownloadError::ProxyError(_)));
    let st = mgr.status();
    assert_eq!(st.state, MemorySemanticState::Error);
    assert!(st.error.as_deref().unwrap_or("").contains("407"));

    // Offline error surfaces Error state.
    let offline_source = Arc::new(MockByteSource::failing(|| {
        BekkoDownloadError::OfflineOrNetwork("DNS lookup failed".to_owned())
    }));
    let mgr_offline = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest.clone(),
        offline_source,
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    let err = mgr_offline.download().await.unwrap_err();
    assert!(matches!(err, BekkoDownloadError::OfflineOrNetwork(_)));
    assert_eq!(mgr_offline.status().state, MemorySemanticState::Error);

    // Metered network defers cleanly to FallbackFtsOnly without hitting source.
    let metered_source = Arc::new(MockByteSource::new(HashMap::new()));
    let mgr_metered = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        metered_source.clone(),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    mgr_metered.set_metered_network(true);
    let err = mgr_metered.download().await.unwrap_err();
    assert!(matches!(err, BekkoDownloadError::MeteredNetworkDeferred));
    assert_eq!(
        mgr_metered.status().state,
        MemorySemanticState::FallbackFtsOnly
    );
    assert_eq!(metered_source.calls(), 0);
}

/// PERF-P0-01: the model unloads a fixed idle time after its last embedding use whether or not
/// engine sessions run (a busy host always has one), and a session ending is not a use.
#[tokio::test(start_paused = true)]
async fn idle_unload_follows_the_last_embedding_use_even_while_sessions_run() {
    let dir = tempdir().unwrap();
    let model_bytes = b"onnx-weights".to_vec();
    let tok_bytes = b"tokenizer".to_vec();
    let notice_bytes = b"MIT".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes,
            fail_after_first_open: None,
        },
    );

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        Arc::new(MockByteSource::new(files)),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    mgr.download().await.unwrap();
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);
    mgr.prewarm();
    assert!(mgr.is_vector_ready());

    // An embedding call restarts the countdown; an active session does not stop it.
    mgr.on_session_started();
    tokio::time::advance(idle - Duration::from_secs(1)).await;
    assert!(!mgr.maybe_unload_if_idle());
    mgr.with_ready_embedder(|emb| assert!(emb.is_some(), "warm embedder"));
    tokio::time::advance(idle - Duration::from_secs(1)).await;
    assert!(!mgr.maybe_unload_if_idle());

    // A session ending is not an embedding use: the countdown keeps running.
    mgr.on_session_ended();
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(mgr.maybe_unload_if_idle());
    assert!(!mgr.is_vector_ready());
    assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(mgr.status().ram_bytes, 0);
    assert!(!mgr.maybe_unload_if_idle(), "already unloaded");

    // Rewarmed while a session runs, then unused: it unloads with the session still active.
    mgr.on_session_started();
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    tokio::time::advance(idle + Duration::from_secs(1)).await;
    assert!(mgr.maybe_unload_if_idle_nonblocking());
    assert!(!mgr.is_vector_ready());
    assert_eq!(mgr.active_sessions(), 1);
}

/// An embedding that outlasts the idle timeout counts as a use until it ends: the reaper must
/// not unload the model the moment it finishes (review round 1, P2).
#[tokio::test]
async fn embedding_longer_than_the_idle_timeout_is_not_idle_when_it_ends() {
    let dir = tempdir().unwrap();
    let model_bytes = b"onnx-weights".to_vec();
    let tok_bytes = b"tokenizer".to_vec();
    let notice_bytes = b"MIT".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes,
            fail_after_first_open: None,
        },
    );

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        Arc::new(MockByteSource::new(files)),
        Duration::from_millis(200),
    );
    mgr.download().await.unwrap();
    mgr.set_inference_backend(Arc::new(SlowInferenceBackend {
        delay: Duration::from_millis(400),
        ..Default::default()
    }));
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    mgr.with_ready_embedder(|emb| {
        emb.expect("warm embedder")
            .embed(&["a long index batch".to_owned()])
            .expect("embed")
    });
    assert!(
        !mgr.maybe_unload_if_idle_nonblocking(),
        "a use that just ended is not idle"
    );
    assert!(mgr.is_vector_ready());
}

#[tokio::test(start_paused = true)]
async fn idle_reaper_unloads_after_idle_and_exits_when_manager_dropped() {
    let dir = tempdir().unwrap();
    let model_bytes = b"onnx-weights".to_vec();
    let tok_bytes = b"tokenizer".to_vec();
    let notice_bytes = b"MIT".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes,
            fail_after_first_open: None,
        },
    );

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        Arc::new(MockByteSource::new(files)),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    mgr.download().await.unwrap();
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    let reaper = mgr.start_idle_reaper(Duration::from_secs(30));
    tokio::task::yield_now().await;
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    tokio::task::yield_now().await;
    let idle = goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS;
    tokio::time::advance(Duration::from_secs(idle - 1)).await;
    tokio::task::yield_now().await;
    assert!(mgr.is_vector_ready());
    mgr.touch_used();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(idle - 1)).await;
    tokio::task::yield_now().await;
    assert!(mgr.is_vector_ready());
    let mut status_rx = mgr.watch_status();
    tokio::time::advance(Duration::from_secs(1)).await;
    status_rx
        .wait_for(|st| st.state == MemorySemanticState::ReadyUnloaded)
        .await
        .expect("idle reaper unloads after deadline");

    assert!(!mgr.is_vector_ready());
    assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);

    // Dropping the last Arc closes the status channel and stops the reaper.
    drop(mgr);
    tokio::time::advance(Duration::from_secs(35)).await;
    reaper.await.unwrap();
}

#[test]
fn default_manifest_pins_real_revision_and_refuses_empty_input_sha256() {
    let manifest = BekkoModelManifest::default_manifest();
    manifest
        .validate()
        .expect("default Bekko manifest must pass strict validation");
    assert_eq!(manifest.revision, BEKKO_DEFAULT_REVISION);
    assert_eq!(manifest.artifacts.len(), 2);
    for art in &manifest.artifacts {
        assert!(
            art.url
                .contains(&format!("/resolve/{BEKKO_DEFAULT_REVISION}/")),
            "artifact URL must pin commit revision: {}",
            art.url
        );
        assert!(
            !art.url.contains("/resolve/main/"),
            "artifact URL must never point to mutable /resolve/main/: {}",
            art.url
        );
        assert_ne!(
            art.sha256, EMPTY_INPUT_SHA256,
            "artifact hash must never be the empty-input placeholder"
        );
    }

    // Validation MUST reject any manifest carrying the empty-input SHA-256 placeholder.
    let mut bad = manifest.clone();
    bad.artifacts[0].sha256 = EMPTY_INPUT_SHA256.to_owned();
    assert!(matches!(
        bad.validate(),
        Err(BekkoDownloadError::InvalidManifest(_))
    ));
}

struct FailingInferenceBackend;

impl BekkoInferenceBackend for FailingInferenceBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, goat2_memory::MemoryError> {
        Err(goat2_memory::MemoryError::IndexUnavailable(
            "simulated ONNX Runtime session load failure".to_owned(),
        ))
    }
    fn unload(&self) {}
    fn is_loaded(&self) -> bool {
        false
    }
    fn embed_batch(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, goat2_memory::MemoryError> {
        Err(goat2_memory::MemoryError::IndexUnavailable(
            "not loaded".to_owned(),
        ))
    }
}

/// SB-03: opening the manager and attaching a backend never read the model file (a host
/// restart used to hash the ~130 MB model twice before serving); prewarm still verifies its
/// SHA-256 before loading, so a model that does not match is refused at load.
#[test]
fn opening_never_hashes_the_model_and_prewarm_still_refuses_a_mismatch() {
    let dir = tempdir().unwrap();
    let manifest = build_test_manifest(b"fake-onnx-model-bytes", b"{}", b"MIT");
    let model_dir = dir
        .path()
        .join("models")
        .join(BEKKO_MODELS_SUBDIR)
        .join(BEKKO_DEFAULT_REVISION);
    std::fs::create_dir_all(&model_dir).unwrap();
    // The manifest's sizes, other model bytes: installed by metadata, wrong by hash.
    std::fs::write(
        model_dir.join("model_quantized.onnx"),
        b"FAKE-ONNX-MODEL-BYTES",
    )
    .unwrap();
    std::fs::write(model_dir.join("tokenizer.json"), b"{}").unwrap();
    std::fs::write(model_dir.join("NOTICE.txt"), b"MIT").unwrap();
    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        Arc::new(MockByteSource::new(HashMap::new())),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    let opened = || mgr.embedder.lock().unwrap().semantic_state();
    assert_eq!(
        opened(),
        MemorySemanticState::FallbackFtsOnly,
        "not hashed at open"
    );
    let backend = Arc::new(FakeInferenceBackend::default());
    mgr.set_inference_backend(backend.clone());
    assert_eq!(
        opened(),
        MemorySemanticState::ReadyUnloaded,
        "not hashed on attach"
    );
    mgr.set_enabled(true);
    assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);

    let refused = mgr.prewarm();
    assert_eq!(refused.state, MemorySemanticState::Error, "{refused:?}");
    assert!(!backend.is_loaded(), "a mismatched model is never loaded");
    assert!(!mgr.is_vector_ready());
}

#[tokio::test]
async fn prewarm_surfaces_error_when_attached_backend_fails_and_helpers_track_install_state() {
    let dir = tempdir().unwrap();
    let model_bytes = b"fake-onnx-model-bytes".to_vec();
    let tok_bytes = b"{\"version\":\"1.0\"}".to_vec();
    let notice_bytes = b"MIT".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes,
            fail_after_first_open: None,
        },
    );

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        Arc::new(MockByteSource::new(files)),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    assert!(!mgr.has_inference_backend());
    assert!(!mgr.is_installed_on_disk());

    let starting = mgr.mark_download_starting();
    assert_eq!(starting.state, MemorySemanticState::Downloading);
    assert_eq!(starting.download_percent, Some(0));
    assert!(starting.error.is_none());

    mgr.download().await.unwrap();
    assert!(mgr.is_installed_on_disk());

    // When a backend IS attached and fails to load into ONNX Runtime, prewarm must report
    // `Error` instead of silently downgrading to `FallbackFtsOnly`.
    mgr.set_inference_backend(Arc::new(FailingInferenceBackend));
    assert!(mgr.has_inference_backend());
    let failed = mgr.prewarm();
    assert_eq!(failed.state, MemorySemanticState::Error);
    assert_eq!(failed.ram_bytes, 0);
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|e| e.contains("simulated ONNX Runtime session load failure"))
    );
    assert!(!mgr.is_vector_ready());

    let err = MemoryError::IndexUnavailable("simulated CoreML batch failure".to_owned());
    mgr.record_semantic_failure(&err);
    let fallback = mgr.status();
    assert_eq!(fallback.state, MemorySemanticState::FallbackFtsOnly);
    assert!(
        fallback
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Exact+FTS5") && e.contains("CoreML batch"))
    );
    assert!(!mgr.is_vector_ready());
}

/// The probe runner keeps what tokio's `output()` gave the probes: stdout captured (a plain spawn
/// would inherit it), stderr kept out of it, and nothing for a failed exit or a missing program.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn metered_probe_returns_stdout_only_for_a_successful_exit() {
    let mut ok = tokio::process::Command::new("/bin/sh");
    ok.args(["-c", "echo metered; echo noise >&2"]);
    assert_eq!(
        run_metered_probe(&mut ok).await.as_deref(),
        Some("metered\n")
    );
    let mut failed = tokio::process::Command::new("/bin/sh");
    failed.args(["-c", "echo metered; exit 3"]);
    assert_eq!(run_metered_probe(&mut failed).await, None);
    let mut missing = tokio::process::Command::new("/nonexistent/goat2-metered-probe");
    assert_eq!(run_metered_probe(&mut missing).await, None);
}

/// A probe that outlives [OS_METERED_PROBE_TIMEOUT] yields None after about that long and its child
/// is killed (kill_on_drop). The child proves it started (pid file) before the timeout under test is
/// armed (finish_metered_probe), per AGENTS.md.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn metered_probe_times_out_to_none_and_kills_the_child() {
    const BOUND: Duration = Duration::from_secs(30);
    let dir = tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let mut slow = tokio::process::Command::new("/bin/sh");
    slow.args([
        "-c",
        "echo $$ > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; exec sleep 60",
        "sh",
    ])
    .arg(&pid_file);
    let child = spawn_metered_probe(&mut slow).expect("spawn the slow probe");
    let ready_by = std::time::Instant::now() + BOUND;
    while !pid_file.exists() {
        assert!(
            std::time::Instant::now() < ready_by,
            "inconclusive: the probe child never started"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let started = std::time::Instant::now();
    assert_eq!(finish_metered_probe(child).await, None);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= OS_METERED_PROBE_TIMEOUT - Duration::from_millis(100),
        "{elapsed:?}"
    );
    assert!(elapsed < OS_METERED_PROBE_TIMEOUT + BOUND, "{elapsed:?}");
    // `ps -o stat= -p <pid>`: a stat line while the process exists (Z once it is a zombie), exit 1
    // with no output once it is gone; anything else is a failed lookup.
    let gone_by = std::time::Instant::now() + BOUND;
    loop {
        let ps = goat2_engine_api::spawn_guard::spawn_locked(|| {
            std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
        })
        .unwrap()
        .wait_with_output()
        .unwrap();
        let stat = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        match (ps.status.success(), stat.is_empty()) {
            (false, true) => break,
            (true, false) if stat.starts_with('Z') => break,
            (true, false) => {}
            _ => panic!("ps lookup failed: {:?} {stat:?}", ps.status),
        }
        if std::time::Instant::now() >= gone_by {
            // Do not leave it running: kill it by pid before failing.
            let _ = goat2_engine_api::spawn_guard::spawn_locked(|| {
                std::process::Command::new("kill")
                    .args(["-9", &pid])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
            })
            .and_then(|mut kill| kill.wait());
            panic!("the timed-out probe child is still running ({stat})");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[test]
fn os_metered_network_parsers_classify_linux_macos_and_windows_outputs() {
    assert!(parse_linux_nm_metered_output("u 1\n"));
    assert!(parse_linux_nm_metered_output("u 3\n"));
    assert!(!parse_linux_nm_metered_output("u 2\n"));
    assert!(!parse_linux_nm_metered_output("u 4\n"));
    assert!(!parse_linux_nm_metered_output("u 0\n"));

    assert_eq!(
        parse_macos_default_interface("   route to: default\n  interface: en0\n").as_deref(),
        Some("en0")
    );
    assert!(parse_macos_ifconfig_metered(
        "en0: flags=8863<UP,BROADCAST>\n\tstate availability: 0 (true)\n\tconstrained\n"
    ));
    assert!(parse_macos_ifconfig_metered(
        "en0: flags=8863<UP>\n\texpensive\n"
    ));
    assert!(parse_macos_ifconfig_metered(
        "pdp_ip0: flags=8051<UP>\n\ttype: Cellular\n"
    ));
    assert!(!parse_macos_ifconfig_metered(
        "en0: flags=8863<UP,BROADCAST,SMART,RUNNING>\n\ttype: Wi-Fi\n\tstatus: active\n"
    ));

    assert_eq!(
        parse_windows_wlan_profile("    State : connected\n    Profile : Office-5G\n").as_deref(),
        Some("Office-5G")
    );
    assert!(parse_windows_netsh_metered(
        "    Cost                   : Fixed\n"
    ));
    assert!(parse_windows_netsh_metered(
        "    Cost                   : Variable\n"
    ));
    assert!(!parse_windows_netsh_metered(
        "    Cost                   : Unrestricted\n"
    ));
}

#[tokio::test(start_paused = true)]
async fn idle_reaper_does_not_tick_when_unloaded() {
    let dir = tempdir().unwrap();
    let mgr = BekkoModelManager::new(dir.path().to_path_buf(), true);
    let reaper = mgr.start_idle_reaper(Duration::from_secs(30));
    tokio::task::yield_now().await;
    for _ in 0..120 {
        tokio::time::advance(Duration::from_secs(30)).await;
        tokio::task::yield_now().await;
    }
    let ticks = mgr.reaper_ticks.load(Ordering::SeqCst);
    reaper.abort();
    assert_eq!(ticks, 0, "idle reaper ticks in one hour: {ticks}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trigger_pressure_unload_unloads_warm_model_off_thread_and_suppresses_prewarm() {
    let dir = tempdir().unwrap();
    let model_bytes = b"onnx-weights".to_vec();
    let tok_bytes = b"tokenizer".to_vec();
    let notice_bytes = b"MIT".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

    let mut files = HashMap::new();
    files.insert(
        manifest.artifacts[0].url.clone(),
        MockArtifactData {
            bytes: model_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[1].url.clone(),
        MockArtifactData {
            bytes: tok_bytes,
            fail_after_first_open: None,
        },
    );
    files.insert(
        manifest.artifacts[2].url.clone(),
        MockArtifactData {
            bytes: notice_bytes,
            fail_after_first_open: None,
        },
    );

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        Arc::new(MockByteSource::new(files)),
        Duration::from_secs(600),
    );
    mgr.download().await.unwrap();
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    assert!(!mgr.is_memory_pressure_active());

    let mut status_rx = mgr.watch_status();
    mgr.trigger_pressure_unload(Duration::from_secs(30));
    assert!(mgr.is_memory_pressure_active());

    tokio::time::timeout(
        Duration::from_secs(5),
        status_rx.wait_for(|st| st.state == MemorySemanticState::ReadyUnloaded),
    )
    .await
    .expect("timed out waiting for off-thread pressure unload")
    .expect("status watch");
    assert!(!mgr.is_vector_ready());
    assert_eq!(mgr.status().ram_bytes, 0);
}
