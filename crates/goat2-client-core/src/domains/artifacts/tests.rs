use goat2_contracts::HostFrame;

use super::*;

fn art_id(hex_char: char) -> String {
    format!("art_{}", hex_char.to_string().repeat(32))
}

fn artv_id(hex_char: char) -> String {
    format!("artv_{}", hex_char.to_string().repeat(32))
}

fn sample_record(
    hex_char: char,
    title: &str,
    kind: &str,
    latest_version: i32,
    updated_at_ms: i64,
    pinned_count: i32,
) -> ArtifactRecord {
    ArtifactRecord {
        artifact_id: art_id(hex_char),
        title: title.to_owned(),
        kind: kind.to_owned(),
        status: "active".to_owned(),
        project_id: Some("proj_1".to_owned()),
        thread_id: Some("thr_1".to_owned()),
        latest_version,
        latest_version_id: artv_id(hex_char),
        capabilities: ArtifactCapabilities::default(),
        origin: "local".to_owned(),
        starred: false,
        version_count: Some(latest_version),
        pinned_count,
        created_at_ms: 1_000,
        updated_at_ms,
    }
}

fn sample_version(
    art_hex: char,
    ver: i32,
    ver_hex: char,
    sha: &str,
    pinned: bool,
) -> ArtifactVersionRecord {
    ArtifactVersionRecord {
        artifact_id: art_id(art_hex),
        version: ver,
        version_id: artv_id(ver_hex),
        content_sha256: sha.to_owned(),
        raw_bytes: 128,
        stored_bytes: 64,
        pinned,
        change: if ver == 1 {
            "create".to_owned()
        } else {
            "replace".to_owned()
        },
        created_at_ms: 1_000 + i64::from(ver) * 100,
    }
}

#[test]
fn live_artifact_changed_event_bumps_epoch_invalidates_stale_detail_and_handles_delete() {
    let mut store = ArtifactStore::new();
    let env = "env-mac-studio";
    assert_eq!(store.epoch_for_environment(env), 0);

    let r1 = sample_record('a', "Architecture Spec", "markdown", 1, 10_000, 0);
    let v1 = sample_version('a', 1, '1', "sha-v1", false);
    let e1 = store
        .apply_detail_snapshot(
            env,
            ArtifactDetail {
                artifact: r1.clone(),
                versions: vec![v1.clone()],
            },
            10_000,
        )
        .expect("detail snapshot");
    assert!(e1 > 0);
    assert!(
        store
            .put_text(
                env,
                &r1.artifact_id,
                &v1.version_id,
                &v1.content_sha256,
                "# v1".into(),
                10_001,
            )
            .expect("put text")
    );
    assert!(store.get_detail(env, &r1.artifact_id).is_some());

    let updated_json = serde_json::json!({
        "type": "artifact_updated",
        "subId": "artifacts",
        "artifact": {
            "artifactId": art_id('a'),
            "title": "Architecture Spec v2",
            "kind": "markdown",
            "status": "active",
            "threadId": "thr_1",
            "latestVersion": 2,
            "latestVersionId": artv_id('2'),
            "capabilities": { "ai": false, "storage": false, "offlineSnapshot": false, "share": false },
            "origin": "local",
            "createdAtMs": 1000,
            "updatedAtMs": 20000
        }
    })
    .to_string();

    let host_frame: HostFrame = serde_json::from_str(&updated_json).expect("valid HostFrame");
    assert!(matches!(host_frame, HostFrame::ArtifactUpdated { .. }));

    let outcome = store
        .apply_artifact_changed_json(env, &updated_json, 20_000)
        .expect("apply update event");
    assert!(outcome.epoch > e1);
    assert_eq!(store.epoch_for_environment(env), outcome.epoch);
    assert!(!outcome.deleted);
    assert!(outcome.detail_invalidated);
    assert!(store.get_detail(env, &r1.artifact_id).is_none());
    assert!(
        store
            .get_text(env, &r1.artifact_id, &v1.version_id, &v1.content_sha256)
            .is_some()
    );
    assert_eq!(
        store
            .get_record(env, &r1.artifact_id)
            .expect("updated record")
            .latest_version,
        2
    );

    let deleted_json = serde_json::json!({
        "type": "artifact_updated",
        "subId": "artifacts",
        "artifact": {
            "artifactId": art_id('a'),
            "title": "Architecture Spec v2",
            "kind": "markdown",
            "status": "active",
            "threadId": "thr_1",
            "latestVersion": 2,
            "latestVersionId": artv_id('2'),
            "capabilities": { "ai": false, "storage": false, "offlineSnapshot": false, "share": false },
            "origin": "local",
            "createdAtMs": 1000,
            "updatedAtMs": 30000
        },
        "deleted": true
    })
    .to_string();
    let del_outcome = store
        .apply_artifact_changed_json(env, &deleted_json, 30_000)
        .expect("apply delete event");
    assert!(del_outcome.deleted);
    assert!(del_outcome.epoch > outcome.epoch);
    assert_eq!(del_outcome.texts_evicted, 1);
    assert!(store.get_record(env, &r1.artifact_id).is_none());
    assert!(
        store
            .get_text(env, &r1.artifact_id, &v1.version_id, &v1.content_sha256)
            .is_none()
    );
}

#[test]
fn bounded_text_and_detail_caches_evict_lru_and_isolate_environments() {
    let limits = ArtifactCacheLimits {
        max_details_per_env: 2,
        max_texts_per_env: 2,
        max_text_bytes: 32,
        max_total_text_bytes_per_env: 48,
    };
    let mut store = ArtifactStore::with_limits(limits).expect("valid limits");
    let env_a = "env-a";
    let env_b = "env-b";

    assert!(
        !store
            .put_text(env_a, &art_id('a'), &artv_id('1'), "s1", "x".repeat(33), 1)
            .expect("oversize skipped")
    );
    assert!(
        store
            .put_text(env_a, &art_id('a'), &artv_id('1'), "s1", "a".repeat(24), 1)
            .expect("t1")
    );
    assert!(
        store
            .put_text(env_a, &art_id('b'), &artv_id('2'), "s2", "b".repeat(24), 2)
            .expect("t2")
    );
    assert!(
        store
            .get_text(env_a, &art_id('a'), &artv_id('1'), "s1")
            .is_some()
    );
    assert!(
        store
            .put_text(env_a, &art_id('c'), &artv_id('3'), "s3", "c".repeat(24), 3)
            .expect("t3")
    );
    assert!(
        store
            .get_text(env_a, &art_id('b'), &artv_id('2'), "s2")
            .is_none()
    );
    assert!(
        store
            .get_text(env_a, &art_id('a'), &artv_id('1'), "s1")
            .is_some()
    );
    assert!(
        store
            .get_text(env_a, &art_id('c'), &artv_id('3'), "s3")
            .is_some()
    );

    for (idx, ch) in ['a', 'b', 'c'].into_iter().enumerate() {
        let rec = sample_record(ch, &format!("Doc {ch}"), "markdown", 1, 100 + idx as i64, 0);
        store
            .apply_detail_snapshot(
                env_a,
                ArtifactDetail {
                    artifact: rec,
                    versions: vec![sample_version(ch, 1, ch, "sha", false)],
                },
                100 + idx as i64,
            )
            .expect("detail");
    }
    assert!(store.get_detail(env_a, &art_id('a')).is_none());
    assert!(store.get_detail(env_a, &art_id('b')).is_some());
    assert!(store.get_detail(env_a, &art_id('c')).is_some());

    let rec_b = sample_record('d', "Env B Doc", "html", 1, 500, 0);
    store
        .apply_list_snapshot(env_b, vec![rec_b.clone()], true, 500)
        .expect("env b list");
    let before_clear = store.epoch_for_environment(env_a);
    let after_clear = store.clear_environment(env_a).expect("clear env a");
    assert!(after_clear > before_clear);
    assert_eq!(store.stats_for_environment(env_a).record_count, 0);
    assert_eq!(store.stats_for_environment(env_b).record_count, 1);
    assert!(store.get_record(env_b, &rec_b.artifact_id).is_some());
}

#[test]
fn deterministic_list_projection_pins_first_updated_desc_and_filters() {
    let mut store = ArtifactStore::new();
    let env = "env-1";
    let mut r_recent_old = sample_record('1', "Alpha Plan", "markdown", 1, 100, 0);
    r_recent_old.thread_id = Some("thr_a".to_owned());
    let mut r_recent_new = sample_record('2', "Beta Chart", "chart_json", 2, 300, 0);
    r_recent_new.thread_id = Some("thr_b".to_owned());
    r_recent_new.starred = true;
    let mut r_pinned_older = sample_record('3', "Gamma Spec", "markdown", 3, 50, 1);
    r_pinned_older.thread_id = Some("thr_a".to_owned());
    let mut r_pinned_newer = sample_record('4', "Delta Spec", "markdown", 2, 200, 2);
    r_pinned_newer.thread_id = Some("thr_a".to_owned());

    store
        .apply_list_snapshot(
            env,
            vec![r_recent_old, r_recent_new, r_pinned_older, r_pinned_newer],
            true,
            400,
        )
        .expect("list snapshot");

    let all = store.project_list(env, &ArtifactListFilter::default());
    let ordered_titles: Vec<&str> = all.ordered.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(
        ordered_titles,
        vec!["Delta Spec", "Gamma Spec", "Beta Chart", "Alpha Plan"]
    );
    assert_eq!(all.pinned.len(), 2);
    assert_eq!(all.recent.len(), 2);

    let search_md = store.project_list(
        env,
        &ArtifactListFilter {
            search_query: "  spec ".to_owned(),
            kind: Some("markdown".to_owned()),
            ..Default::default()
        },
    );
    assert_eq!(search_md.total_count, 2);
    assert_eq!(search_md.pinned[0].title, "Delta Spec");
    assert_eq!(search_md.pinned[1].title, "Gamma Spec");

    let thread_a = store.project_thread_artifacts(env, "thr_a");
    let thread_titles: Vec<&str> = thread_a.ordered.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(
        thread_titles,
        vec!["Delta Spec", "Gamma Spec", "Alpha Plan"]
    );
}

#[test]
fn expected_version_conflict_is_detected_before_wire_dispatch() {
    let mut store = ArtifactStore::new();
    let env = "env-1";
    let rec = sample_record('a', "Plan", "markdown", 3, 1000, 0);
    store
        .apply_list_snapshot(env, vec![rec.clone()], true, 1000)
        .expect("seed");

    let err = store
        .build_checked_update_frame(
            env,
            "req-1",
            "cr-1",
            &ArtifactUpdateInput {
                artifact_id: rec.artifact_id.clone(),
                expected_version: 2,
                text: Some("# stale".to_owned()),
                old_text: None,
                new_text: None,
            },
        )
        .expect_err("stale expectedVersion must fail");
    assert_eq!(
        err,
        ArtifactStoreError::VersionConflict {
            artifact_id: rec.artifact_id.clone(),
            expected_version: 2,
            actual_version: 3,
        }
    );

    let ok_frame = store
        .build_checked_update_frame(
            " env-1 ",
            "req-2",
            "cr-2",
            &ArtifactUpdateInput {
                artifact_id: rec.artifact_id.clone(),
                expected_version: 3,
                text: Some("# fresh".to_owned()),
                old_text: None,
                new_text: None,
            },
        )
        .expect("matching expectedVersion succeeds with trimmed env id");
    assert_eq!(ok_frame.method, "artifact_update");
    assert!(ok_frame.phone_allowed);

    // Regression (P2 #3): padded environment_id must still detect version conflicts & hit cache.
    assert!(store.get_record(" env-1 ", &rec.artifact_id).is_some());
    assert_eq!(
        store.epoch_for_environment(" env-1 "),
        store.epoch_for_environment("env-1")
    );
    assert!(matches!(
        store.build_checked_update_frame(
            " env-1 ",
            "req-3",
            "cr-3",
            &ArtifactUpdateInput {
                artifact_id: rec.artifact_id,
                expected_version: 2,
                text: Some("# stale padded".to_owned()),
                old_text: None,
                new_text: None,
            },
        ),
        Err(ArtifactStoreError::VersionConflict { .. })
    ));
}

#[test]
fn complete_vs_partial_list_reconciliation_and_metadata_only_live_update() {
    let mut store = ArtifactStore::new();
    let env = "env-reconcile";
    let r1 = sample_record('a', "Keep Me", "markdown", 1, 100, 0);
    let r2 = sample_record('b', "Gone Later", "html", 1, 200, 0);
    store
        .apply_detail_snapshot(
            env,
            ArtifactDetail {
                artifact: r1.clone(),
                versions: vec![sample_version('a', 1, '1', "sha-a", false)],
            },
            100,
        )
        .expect("detail r1");
    store
        .apply_list_snapshot(env, vec![r1.clone(), r2.clone()], true, 200)
        .expect("initial complete list");
    assert!(
        store
            .put_text(
                env,
                &r2.artifact_id,
                &artv_id('b'),
                "sha-b",
                "<p>bye</p>".into(),
                201,
            )
            .expect("put r2 text")
    );

    store
        .apply_list_snapshot(env, vec![r1.clone()], false, 300)
        .expect("partial list");
    assert!(store.get_record(env, &r2.artifact_id).is_some());
    assert!(
        store
            .get_text(env, &r2.artifact_id, &artv_id('b'), "sha-b")
            .is_some()
    );

    let mut r1_renamed = r1.clone();
    r1_renamed.title = "Renamed Title".to_owned();
    r1_renamed.starred = true;
    r1_renamed.updated_at_ms = 350;
    let out = store
        .apply_artifact_changed_event(
            env,
            ArtifactChangedEvent {
                sub_id: Some("artifacts".to_owned()),
                artifact: r1_renamed,
                deleted: false,
            },
            350,
        )
        .expect("metadata-only event");
    assert!(!out.detail_invalidated);
    assert_eq!(
        store
            .get_detail(env, &r1.artifact_id)
            .expect("detail stays warm")
            .artifact
            .title,
        "Renamed Title"
    );

    store
        .apply_list_snapshot(env, vec![r1], true, 400)
        .expect("complete list");
    assert!(store.get_record(env, &r2.artifact_id).is_none());
    assert!(
        store
            .get_text(env, &r2.artifact_id, &artv_id('b'), "sha-b")
            .is_none()
    );
}

#[test]
fn pin_toggle_enforces_25_pin_limit_and_offline_guard() {
    let mut versions = Vec::new();
    for i in 1..=25 {
        versions.push(sample_version('a', i, '1', "sha", true));
    }
    versions.push(sample_version('a', 26, '2', "sha2", false));

    let at_limit = pin_toggle(&versions, 26, true);
    assert_eq!(at_limit.action, ArtifactPinAction::Pin);
    assert!(at_limit.disabled);
    assert_eq!(at_limit.reason, Some(ArtifactPinDisableReason::Limit));

    let unpin_allowed = pin_toggle(&versions, 1, true);
    assert_eq!(unpin_allowed.action, ArtifactPinAction::Unpin);
    assert!(!unpin_allowed.disabled);
    assert_eq!(unpin_allowed.reason, None);

    let offline = pin_toggle(&versions, 1, false);
    assert_eq!(offline.action, ArtifactPinAction::Unpin);
    assert!(offline.disabled);
    assert_eq!(offline.reason, Some(ArtifactPinDisableReason::Offline));
}

#[test]
fn turn_artifact_projection_matches_rn_and_ios_semantics() {
    let aid = art_id('9');
    let out = serde_json::json!({
        "status": "ok",
        "value": {
            "artifact": { "artifactId": aid, "title": "Release Plan", "latestVersion": 3 },
            "version": { "version": 3 }
        }
    })
    .to_string();
    let input = serde_json::json!({
        "path": "artifact.create",
        "args": { "title": "Draft", "kind": "markdown", "text": "# Hi" }
    })
    .to_string();
    let projected = project_turn_artifact("mcp__goat__goat_call", &input, &out, "item-1")
        .expect("projected ref");
    assert_eq!(projected.artifact_id.as_deref(), Some(aid.as_str()));
    assert_eq!(projected.title, "Release Plan");
    assert_eq!(projected.version, Some(3));
    assert!(projected.pending_source_item_id.is_none());

    assert!(
        project_turn_artifact(
            "goat_artifact_create",
            r#"{"title":"Fail"}"#,
            r#"{"isError":true,"content":[{"text":"boom"}]}"#,
            "item-2"
        )
        .is_none()
    );

    let update_fallback = project_turn_artifact(
        "goat_artifact_update completed",
        &serde_json::json!({"artifactId": aid, "expectedVersion": 4, "title": "Updated"})
            .to_string(),
        "{}",
        "item-3",
    )
    .expect("update fallback");
    assert_eq!(update_fallback.artifact_id.as_deref(), Some(aid.as_str()));
    assert_eq!(update_fallback.version, Some(5));
}
