use std::collections::HashMap;
use std::sync::atomic::Ordering as AtomicOrdering;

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

pub(super) mod support;
use self::support::{
    FakeInferenceBackend, MockArtifactData, MockByteSource, SlowInferenceBackend,
    build_test_manifest,
};

fn files_for(
    manifest: &BekkoModelManifest,
    payloads: &[&[u8]],
) -> HashMap<String, MockArtifactData> {
    manifest
        .artifacts
        .iter()
        .zip(payloads.iter())
        .map(|(art, bytes)| {
            (
                art.url.clone(),
                MockArtifactData {
                    bytes: bytes.to_vec(),
                    fail_after_first_open: None,
                },
            )
        })
        .collect()
}

fn make_mgr(
    dir: &Path,
    manifest: BekkoModelManifest,
    source: Arc<MockByteSource>,
    idle: Duration,
) -> Arc<BekkoModelManager> {
    BekkoModelManager::with_manifest_and_source(dir.to_path_buf(), true, manifest, source, idle)
}

async fn installed_mgr(dir: &Path, idle: Duration) -> Arc<BekkoModelManager> {
    let manifest = build_test_manifest(b"onnx-weights", b"tokenizer", b"MIT");
    let files = files_for(&manifest, &[b"onnx-weights", b"tokenizer", b"MIT"]);
    let mgr = make_mgr(dir, manifest, Arc::new(MockByteSource::new(files)), idle);
    mgr.download().await.unwrap();
    mgr
}

#[test]
fn manifest_validation_rejects_traversal_bad_hash_non_https_zero_size_and_duplicates() {
    assert!(BekkoModelManifest::default_manifest().validate().is_ok());
    let base = build_test_manifest(b"onnx", b"tok", b"mit");
    assert!(base.validate().is_ok());

    for mutate in [
        (|m: &mut BekkoModelManifest| m.artifacts[0].filename = "../escape.onnx".into())
            as fn(&mut BekkoModelManifest),
        |m| m.revision = "../bad".into(),
        |m| m.artifacts[0].sha256 = "not-a-sha256".into(),
        |m| m.artifacts[0].url = "http://example.test/model.onnx".into(),
        |m| m.artifacts[0].size_bytes = 0,
        |m| m.artifacts[1].filename = m.artifacts[0].filename.clone(),
    ] {
        let mut bad = base.clone();
        mutate(&mut bad);
        assert!(matches!(
            bad.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));
    }
}

#[tokio::test]
async fn full_download_verifies_sha256_and_second_call_is_already_installed_idempotent() {
    let dir = tempdir().unwrap();
    let model_bytes = vec![0x42u8; 32 * 1024];
    let tok_bytes = b"{\"version\":\"1.0\"}".to_vec();
    let notice_bytes = b"MIT License".to_vec();
    let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);
    let source = Arc::new(MockByteSource::new(files_for(
        &manifest,
        &[&model_bytes, &tok_bytes, &notice_bytes],
    )));
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);
    let mgr = make_mgr(dir.path(), manifest, source.clone(), idle);

    assert_eq!(
        mgr.model_dir(),
        dir.path()
            .join("models")
            .join("bekko-embedding-v1-a8m")
            .join(BEKKO_DEFAULT_REVISION)
    );
    assert_eq!(mgr.status().state, MemorySemanticState::NotDownloaded);

    let (_tx, rx1) = watch::channel(false);
    assert!(matches!(
        mgr.ensure_downloaded(rx1, false).await.unwrap(),
        BekkoInstallOutcome::Downloaded {
            resumed_from_bytes: 0,
            ..
        }
    ));
    assert_eq!(source.calls(), 3);
    assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(mgr.status().download_percent, Some(100));

    let (_tx2, rx2) = watch::channel(false);
    assert!(matches!(
        mgr.ensure_downloaded(rx2, false).await.unwrap(),
        BekkoInstallOutcome::AlreadyInstalled { .. }
    ));
    assert_eq!(source.calls(), 3);

    let cold = mgr.prewarm();
    assert_eq!(cold.state, MemorySemanticState::FallbackFtsOnly);
    assert_eq!(cold.ram_bytes, 0);
    assert!(cold.error.as_deref().is_some_and(|e| e.contains("backend")));
    assert!(!mgr.is_vector_ready() && mgr.with_ready_embedder(|e| e.is_none()));

    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    let warm = mgr.prewarm();
    assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
    assert_eq!(warm.ram_bytes, BEKKO_ESTIMATED_RAM_BYTES);
    assert!(mgr.is_vector_ready() && mgr.with_ready_embedder(|e| e.is_some_and(|e| e.is_ready())));
}

#[tokio::test]
async fn interrupted_download_preserves_part_and_resumes_over_http_range() {
    let dir = tempdir().unwrap();
    let model_bytes: Vec<u8> = (0..(40 * 1024)).map(|i| (i % 251) as u8).collect();
    let manifest = build_test_manifest(&model_bytes, b"{\"tok\":true}", b"MIT");
    let mut files = files_for(&manifest, &[&model_bytes, b"{\"tok\":true}", b"MIT"]);
    files
        .get_mut(&manifest.artifacts[0].url)
        .unwrap()
        .fail_after_first_open = Some(12 * 1024);

    let source = Arc::new(MockByteSource::new(files));
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);
    let mgr = make_mgr(dir.path(), manifest.clone(), source.clone(), idle);

    assert!(matches!(
        mgr.download().await.unwrap_err(),
        BekkoDownloadError::SizeMismatch { actual: 12288, .. }
    ));
    let part_path = mgr.artifact_part_path(&manifest.artifacts[0]).unwrap();
    assert_eq!(std::fs::metadata(&part_path).unwrap().len(), 12 * 1024);

    let (_tx, rx) = watch::channel(false);
    assert!(matches!(
        mgr.ensure_downloaded(rx, false).await.unwrap(),
        BekkoInstallOutcome::Downloaded {
            resumed_from_bytes: 12288,
            ..
        }
    ));
    assert!(
        source
            .ranges()
            .iter()
            .any(|(url, start)| url == &manifest.artifacts[0].url && *start == 12 * 1024)
    );
    assert!(!part_path.exists());
    assert_eq!(
        std::fs::read(mgr.artifact_final_path(&manifest.artifacts[0]).unwrap()).unwrap(),
        model_bytes
    );
}

#[tokio::test]
async fn corrupted_checksum_deletes_part_and_never_promotes() {
    let dir = tempdir().unwrap();
    let good = b"expected-onnx-payload";
    let corrupt = b"CORRUPTED-onnx-payloa";
    assert_eq!(good.len(), corrupt.len());
    let manifest = BekkoModelManifest {
        model_id: BEKKO_MODEL_ID.to_owned(),
        revision: BEKKO_DEFAULT_REVISION.to_owned(),
        license: BEKKO_LICENSE.to_owned(),
        artifacts: vec![BekkoArtifactSpec {
            filename: "model_quantized.onnx".to_owned(),
            url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
            sha256: sha256_hex(good),
            size_bytes: good.len() as u64,
        }],
    };
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);
    let mgr = make_mgr(
        dir.path(),
        manifest.clone(),
        Arc::new(MockByteSource::new(files_for(&manifest, &[corrupt]))),
        idle,
    );

    assert!(matches!(
        mgr.download().await.unwrap_err(),
        BekkoDownloadError::ChecksumMismatch { .. }
    ));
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
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);

    let mgr_proxy = make_mgr(
        dir.path(),
        manifest.clone(),
        Arc::new(MockByteSource::failing(|| {
            BekkoDownloadError::ProxyError("HTTP 407 Proxy Authentication Required".to_owned())
        })),
        idle,
    );
    assert!(matches!(
        mgr_proxy.download().await.unwrap_err(),
        BekkoDownloadError::ProxyError(_)
    ));
    let st = mgr_proxy.status();
    assert_eq!(st.state, MemorySemanticState::Error);
    assert!(st.error.as_deref().unwrap_or("").contains("407"));

    let mgr_off = make_mgr(
        dir.path(),
        manifest.clone(),
        Arc::new(MockByteSource::failing(|| {
            BekkoDownloadError::OfflineOrNetwork("DNS lookup failed".to_owned())
        })),
        idle,
    );
    assert!(matches!(
        mgr_off.download().await.unwrap_err(),
        BekkoDownloadError::OfflineOrNetwork(_)
    ));
    assert_eq!(mgr_off.status().state, MemorySemanticState::Error);

    let metered_src = Arc::new(MockByteSource::new(HashMap::new()));
    let mgr_met = make_mgr(dir.path(), manifest, metered_src.clone(), idle);
    mgr_met.set_metered_network(true);
    assert!(matches!(
        mgr_met.download().await.unwrap_err(),
        BekkoDownloadError::MeteredNetworkDeferred
    ));
    assert_eq!(mgr_met.status().state, MemorySemanticState::FallbackFtsOnly);
    assert_eq!(metered_src.calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn idle_unload_follows_the_last_embedding_use_even_while_sessions_run() {
    let dir = tempdir().unwrap();
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);
    let mgr = installed_mgr(dir.path(), idle).await;
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    mgr.prewarm();
    assert!(mgr.is_vector_ready());

    mgr.on_session_started();
    tokio::time::advance(idle - Duration::from_secs(1)).await;
    assert!(!mgr.maybe_unload_if_idle());
    mgr.with_ready_embedder(|emb| assert!(emb.is_some()));
    tokio::time::advance(idle - Duration::from_secs(1)).await;
    assert!(!mgr.maybe_unload_if_idle());

    mgr.on_session_ended();
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(mgr.maybe_unload_if_idle() && !mgr.is_vector_ready());
    assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(mgr.status().ram_bytes, 0);
    assert!(!mgr.maybe_unload_if_idle());

    mgr.on_session_started();
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    tokio::time::advance(idle + Duration::from_secs(1)).await;
    assert!(mgr.maybe_unload_if_idle() && !mgr.is_vector_ready());
    assert_eq!(mgr.active_sessions(), 1);
}

#[tokio::test]
async fn embedding_longer_than_the_idle_timeout_is_not_idle_when_it_ends() {
    let dir = tempdir().unwrap();
    let mgr = installed_mgr(dir.path(), Duration::from_millis(200)).await;
    mgr.set_inference_backend(Arc::new(SlowInferenceBackend {
        delay: Duration::from_millis(400),
        ..Default::default()
    }));
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    mgr.with_ready_embedder(|emb| {
        emb.unwrap()
            .embed(&["a long index batch".to_owned()])
            .unwrap()
    });
    assert!(!mgr.maybe_unload_if_idle() && mgr.is_vector_ready());
}

#[tokio::test(start_paused = true)]
async fn idle_reaper_unloads_after_idle_and_exits_when_manager_dropped() {
    let dir = tempdir().unwrap();
    let idle_secs = goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS;
    let mgr = installed_mgr(dir.path(), Duration::from_secs(idle_secs)).await;
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    let reaper = mgr.start_idle_reaper(Duration::from_secs(30));
    tokio::task::yield_now().await;
    mgr.prewarm();
    assert!(mgr.is_vector_ready());
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(idle_secs - 1)).await;
    tokio::task::yield_now().await;
    assert!(mgr.is_vector_ready());
    mgr.touch_used();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(idle_secs - 1)).await;
    tokio::task::yield_now().await;
    assert!(mgr.is_vector_ready());
    let mut status_rx = mgr.watch_status();
    tokio::time::advance(Duration::from_secs(1)).await;
    status_rx
        .wait_for(|st| st.state == MemorySemanticState::ReadyUnloaded)
        .await
        .unwrap();

    assert!(!mgr.is_vector_ready() && mgr.status().state == MemorySemanticState::ReadyUnloaded);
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
    let manifest = build_test_manifest(b"fake-onnx-model-bytes", b"{\"version\":\"1.0\"}", b"MIT");
    let files = files_for(
        &manifest,
        &[b"fake-onnx-model-bytes", b"{\"version\":\"1.0\"}", b"MIT"],
    );
    let idle = Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS);
    let mgr = make_mgr(
        dir.path(),
        manifest,
        Arc::new(MockByteSource::new(files)),
        idle,
    );
    assert!(!mgr.has_inference_backend() && !mgr.is_installed_on_disk());

    let starting = mgr.mark_download_starting();
    assert_eq!(starting.state, MemorySemanticState::Downloading);
    assert_eq!(starting.download_percent, Some(0));
    assert!(starting.error.is_none());

    mgr.download().await.unwrap();
    assert!(mgr.is_installed_on_disk());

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

    mgr.record_semantic_failure(&MemoryError::IndexUnavailable(
        "simulated CoreML batch failure".to_owned(),
    ));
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
    let mgr = installed_mgr(dir.path(), Duration::from_secs(600)).await;
    mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
    mgr.prewarm();
    assert!(mgr.is_vector_ready() && !mgr.is_memory_pressure_active());

    let mut status_rx = mgr.watch_status();
    mgr.trigger_pressure_unload(Duration::from_secs(30));
    assert!(mgr.is_memory_pressure_active());

    tokio::time::timeout(
        Duration::from_secs(5),
        status_rx.wait_for(|st| st.state == MemorySemanticState::ReadyUnloaded),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!mgr.is_vector_ready() && mgr.status().ram_bytes == 0);
}
