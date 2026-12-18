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

    let running = store
        .update_job_progress(&job.job_id, MediaJobStatus::Running, 40, None, None, 1_200)
        .expect("running");
    assert_eq!(running.progress_percent, 40);

    assert!(matches!(
        store.update_job_progress(&job.job_id, MediaJobStatus::Running, 20, None, None, 1_300),
        Err(MediaStudioDomainError::InvalidProgress { percent: 20 })
    ));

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
fn preview_cache_enforces_root_containment_and_never_deletes_pinned_shared_paths() {
    let mut store = MediaStudioStore::with_cache_limits("env-1", 1_000, 3);

    // P1-9 regression: absolute, drive-prefixed, backslash, and traversal paths are rejected.
    for unsafe_path in [
        "/outside/cache.png",
        "C:\\outside.png",
        "cache\\a.png",
        "cache//dup.png",
        "./a.png",
        "../escape.png",
    ] {
        assert!(
            matches!(
                store.put_preview_cache(MediaPreviewCacheEntry {
                    asset_id: "bad".into(),
                    local_path: unsafe_path.into(),
                    byte_size: 100,
                    mime_type: "image/png".into(),
                    last_accessed_ms: 10,
                    pinned: false,
                }),
                Err(MediaStudioDomainError::InvalidCachePath { .. })
            ),
            "expected InvalidCachePath for {unsafe_path:?}"
        );
    }

    // P1-9 regression: pinned A and unpinned B share `cache/shared.png`.
    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a1".into(),
            local_path: "cache/shared.png".into(),
            byte_size: 400,
            mime_type: "image/png".into(),
            last_accessed_ms: 100,
            pinned: true,
        })
        .expect("put pinned a1");
    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "b1".into(),
            local_path: "cache/shared.png".into(),
            byte_size: 400,
            mime_type: "image/png".into(),
            last_accessed_ms: 200,
            pinned: false,
        })
        .expect("put unpinned b1");

    // Inserting c1 (400B) evicts unpinned b1, but MUST NOT return `cache/shared.png` for deletion
    // because pinned a1 still references it!
    let evicted = store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "c1".into(),
            local_path: "cache/c1.png".into(),
            byte_size: 400,
            mime_type: "image/png".into(),
            last_accessed_ms: 300,
            pinned: true,
        })
        .expect("put c1");
    assert!(
        evicted.is_empty(),
        "shared path referenced by pinned entry must not be evicted: {evicted:?}"
    );
    assert!(store.preview_cache_entry("b1").is_none());
    assert!(store.preview_cache_entry("a1").is_some());

    // Inserting d1 cannot fit because both a1 and c1 are pinned -> fails atomically.
    assert!(matches!(
        store.put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "d1".into(),
            local_path: "cache/d1.png".into(),
            byte_size: 300,
            mime_type: "image/png".into(),
            last_accessed_ms: 400,
            pinned: false,
        }),
        Err(MediaStudioDomainError::CacheBudgetExceeded { .. })
    ));
    assert_eq!(store.preview_cache_stats().entry_count, 2);
}

#[test]
fn gallery_environment_isolation_filter_wake_export_and_shared_delete() {
    let mut store = MediaStudioStore::new("env-1");

    // P1-8 regression: foreign environment rejected.
    let mut foreign = sample_asset("f1", MediaAssetSource::Uploaded, 500);
    foreign.environment_id = "env-other".into();
    assert!(matches!(
        store.upsert_asset(foreign),
        Err(MediaStudioDomainError::EnvironmentMismatch { .. })
    ));

    store
        .upsert_asset(sample_asset("a1", MediaAssetSource::Generated, 1_000))
        .expect("a1");
    store
        .upsert_asset(sample_asset("a2", MediaAssetSource::Uploaded, 2_000))
        .expect("a2");
    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a1".into(),
            local_path: "cache/shared.png".into(),
            byte_size: 512,
            mime_type: "image/png".into(),
            last_accessed_ms: 1_000,
            pinned: false,
        })
        .expect("cache a1");
    store
        .put_preview_cache(MediaPreviewCacheEntry {
            asset_id: "a2".into(),
            local_path: "cache/shared.png".into(),
            byte_size: 512,
            mime_type: "image/png".into(),
            last_accessed_ms: 1_100,
            pinned: false,
        })
        .expect("cache a2");

    // P2 regression: set_filter emits FilterUpdated change.
    let before_rev = store.revision();
    store.set_filter(MediaGalleryFilter {
        kind: Some(MediaAssetKind::Image),
        source: Some(MediaAssetSource::Uploaded),
        query: String::new(),
    });
    assert!(store.revision() > before_rev);

    let export_req = store
        .build_export_request("a1", "photos://album/goat")
        .expect("export");
    assert_eq!(export_req.method, "media.asset.export");
    store
        .complete_export("a1", Ok("photos://album/goat/a1.png".into()))
        .expect("complete export");

    // Deleting a1 while a2 still references `cache/shared.png` does NOT mark it for deletion;
    // deleting a2 afterward DOES return `Some("cache/shared.png")`.
    let del1 = store.build_delete_asset_plan("a1").expect("del a1");
    assert_eq!(del1.evicted_local_path, None);
    let del2 = store.build_delete_asset_plan("a2").expect("del a2");
    assert_eq!(del2.evicted_local_path.as_deref(), Some("cache/shared.png"));
}
