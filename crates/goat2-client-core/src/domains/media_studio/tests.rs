//! Deterministic unit tests for the `media_studio` domain store.

use super::*;

fn sample_asset(id: &str, source: MediaAssetSource, created_at_ms: u64) -> MediaAsset {
    MediaAsset {
        asset_id: id.into(),
        environment_id: "env-1".into(),
        kind: MediaAssetKind::Image,
        source,
        model_id: Some("nano-banana".into()),
        aspect_ratio: "16:9".into(),
        mime_type: "image/png".into(),
        width: 1920,
        height: 1080,
        byte_size: 400_000,
        prompt: Some(format!("prompt for {id}")),
        created_at_ms,
        job_id: None,
        export_state: MediaExportState::Idle,
    }
}

#[test]
fn job_progress_tracker_enforces_state_machine_and_aspect_validation() {
    let mut store = MediaStudioStore::new("env-1");

    // Bad aspect ratios rejected.
    for bad in ["wide", "0:1", "16:0", "99:1"] {
        assert!(matches!(
            store.enqueue_generation_job(
                "google",
                "imagen",
                MediaAssetKind::Image,
                bad,
                "sunset",
                1_000
            ),
            Err(MediaStudioDomainError::InvalidAspectRatio { .. })
        ));
    }

    let (job, rpc) = store
        .enqueue_generation_job(
            "google",
            "imagen-3",
            MediaAssetKind::Image,
            "16:9",
            "alpine sunrise",
            1_000,
        )
        .expect("enqueue job");
    assert_eq!(rpc.method, "media.generate");
    assert_eq!(job.status, MediaJobStatus::Queued);

    // Queued -> Completed directly is forbidden (must enter Running first).
    assert!(matches!(
        store.update_job_progress(
            &job.job_id,
            MediaJobStatus::Completed,
            100,
            None,
            None,
            1_100
        ),
        Err(MediaStudioDomainError::InvalidTransition { .. })
    ));

    // Queued -> Running (40%) -> Running (70%).
    let running = store
        .update_job_progress(&job.job_id, MediaJobStatus::Running, 40, None, None, 1_200)
        .expect("running");
    assert_eq!(running.progress_percent, 40);

    // Regressing progress while running is rejected.
    assert!(matches!(
        store.update_job_progress(&job.job_id, MediaJobStatus::Running, 20, None, None, 1_300),
        Err(MediaStudioDomainError::InvalidProgress { percent: 20 })
    ));

    // Running -> Completed pins progress to 100 and seals terminal state.
    let done = store
        .update_job_progress(
            &job.job_id,
            MediaJobStatus::Completed,
            95,
            Some("asset-1".into()),
            None,
            1_500,
        )
        .expect("complete");
    assert_eq!(done.progress_percent, 100);
    assert_eq!(done.output_asset_id.as_deref(), Some("asset-1"));
    assert!(store.active_jobs().is_empty());

    // Terminal job refuses further transitions.
    assert!(matches!(
        store.update_job_progress(
            &job.job_id,
            MediaJobStatus::Cancelled,
            100,
            None,
            None,
            1_600
        ),
        Err(MediaStudioDomainError::InvalidTransition { .. })
    ));
}

#[test]
fn bounded_preview_cache_evicts_lru_and_preserves_pinned_atomically() {
    let mut store = MediaStudioStore::with_cache_limits("env-1", 1_000, 3);

    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a1".into(),
            local_path: "cache/a1.jpg".into(),
            byte_size: 400,
            mime_type: "image/jpeg".into(),
            last_accessed_ms: 100,
            pinned: false,
        })
        .expect("put a1");
    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a2".into(),
            local_path: "cache/a2.jpg".into(),
            byte_size: 400,
            mime_type: "image/jpeg".into(),
            last_accessed_ms: 200,
            pinned: true,
        })
        .expect("put a2 pinned");

    // Touch a1 so it is newer than a2, though a2 is pinned so a1 is still the only evictable entry.
    assert!(store.touch_preview_cache("a1", 300));

    // Inserting a3 (400 bytes) needs 400 + 400 + 400 = 1200 > 1000 -> evicts unpinned a1.
    let evicted = store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a3".into(),
            local_path: "cache/a3.jpg".into(),
            byte_size: 400,
            mime_type: "image/jpeg".into(),
            last_accessed_ms: 400,
            pinned: true,
        })
        .expect("put a3");
    assert_eq!(evicted, vec!["cache/a1.jpg"]);
    assert!(store.preview_cache_entry("a1").is_none());
    assert_eq!(store.preview_cache_stats().total_bytes, 800);

    // Inserting a4 (300 bytes) cannot fit because both a2 (400) and a3 (400) are pinned!
    // Must fail atomically without evicting a2 or a3.
    assert!(matches!(
        store.put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a4".into(),
            local_path: "cache/a4.jpg".into(),
            byte_size: 300,
            mime_type: "image/jpeg".into(),
            last_accessed_ms: 500,
            pinned: false,
        }),
        Err(MediaStudioDomainError::CacheBudgetExceeded { .. })
    ));
    assert_eq!(store.preview_cache_stats().entry_count, 2);
}

#[test]
fn gallery_export_and_delete_actions_sync_cache() {
    let mut store = MediaStudioStore::new("env-1");
    store
        .upsert_asset(sample_asset("a1", MediaAssetSource::Generated, 1_000))
        .expect("a1");
    store
        .upsert_asset(sample_asset("a2", MediaAssetSource::Uploaded, 2_000))
        .expect("a2");
    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a1".into(),
            local_path: "cache/a1.png".into(),
            byte_size: 512,
            mime_type: "image/png".into(),
            last_accessed_ms: 1_000,
            pinned: false,
        })
        .expect("cache a1");

    let export_req = store
        .build_export_request("a1", "photos://album/goat")
        .expect("export");
    assert_eq!(export_req.method, "media.asset.export");
    store
        .complete_export("a1", Ok("photos://album/goat/a1.png".into()))
        .expect("complete export");
    assert!(matches!(
        store.asset("a1").expect("a1").export_state,
        MediaExportState::Exported { .. }
    ));

    let delete_plan = store.build_delete_asset_plan("a1").expect("delete plan");
    assert_eq!(delete_plan.request.method, "media.asset.delete");
    assert_eq!(
        delete_plan.evicted_local_path.as_deref(),
        Some("cache/a1.png")
    );
    assert!(store.asset("a1").is_none());
    assert!(store.preview_cache_entry("a1").is_none());
}
