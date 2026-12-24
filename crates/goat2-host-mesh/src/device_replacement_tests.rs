use super::*;

const NOW: u64 = 1_800_000_000_000;

fn replace_a() -> Request {
    Request {
        target_node_id: "laptop-c".into(),
        prefer_make_hub: true,
        replacing_node_id: Some("laptop-a".into()),
        expected_previous_hub_node_id: None,
    }
}

#[test]
fn a_saved_request_is_private_complete_and_survives_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load(dir.path()).unwrap(), None);
    let saved = arm(dir.path(), replace_a(), NOW).unwrap();
    assert_eq!(load(dir.path()).unwrap(), Some(saved.clone()));
    let wire: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join(FILE)).unwrap()).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({
            "version": 1, "operationId": saved.operation_id, "targetNodeId": "laptop-c",
            "preferMakeHub": true, "replacingNodeId": "laptop-a",
            "expectedPreviousHubNodeId": "laptop-a", "createdAtMs": NOW,
            "expiresAtMs": NOW + TTL_MS, "phase": "armed", "lastError": null,
        })
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |name| {
            let meta = std::fs::metadata(dir.path().join(name)).unwrap();
            meta.permissions().mode() & 0o777
        };
        assert_eq!(mode(FILE), 0o600);
        // A looser file from elsewhere becomes private again with the next change.
        let loose = std::fs::Permissions::from_mode(0o644);
        std::fs::set_permissions(dir.path().join(FILE), loose).unwrap();
        assert!(advance(dir.path(), &saved.operation_id, Phase::EnrollingHub, None).unwrap());
        assert_eq!(mode(FILE), 0o600);
    }
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [FILE], "no staged file stays behind");
}

#[test]
fn replacing_one_computer_never_permits_taking_the_hub_from_another() {
    let dir = tempfile::tempdir().unwrap();
    let implied = arm(dir.path(), replace_a(), NOW).unwrap();
    assert!(implied.may_take_hub_from("laptop-a"));
    assert!(!implied.may_take_hub_from("studio-b"));
    let named = Request {
        expected_previous_hub_node_id: Some("studio-b".into()),
        ..replace_a()
    };
    let named = arm(dir.path(), named, NOW).unwrap();
    assert!(named.may_take_hub_from("studio-b"));
    assert!(!named.may_take_hub_from("laptop-a"));
    let open = Request {
        replacing_node_id: None,
        ..replace_a()
    };
    assert!(
        arm(dir.path(), open, NOW)
            .unwrap()
            .may_take_hub_from("studio-b")
    );
}

#[test]
fn a_main_bot_is_found_under_its_first_computer() {
    assert_eq!(main_bot_key("laptop-a"), "laptop-a/goat");
}

#[test]
fn a_request_ends_after_thirty_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let saved = arm(dir.path(), replace_a(), NOW).unwrap();
    assert!(saved.is_active(NOW + TTL_MS - 1));
    assert!(!saved.is_active(NOW + TTL_MS));
    // A clock that is corrected a little keeps the request. One set far back must not extend it.
    assert!(saved.is_active(NOW - 60_000));
    assert!(!saved.is_active(NOW - 3_600_000));
}

#[test]
fn late_progress_cannot_revive_a_cancelled_or_replaced_request() {
    let dir = tempfile::tempdir().unwrap();
    let first = arm(dir.path(), replace_a(), NOW).unwrap();
    let step = |op: &str, phase| advance(dir.path(), op, phase, Some("why")).unwrap();
    assert!(step(&first.operation_id, Phase::EnrollingHub));
    let before = cancel(dir.path()).unwrap().unwrap();
    assert_eq!(before.phase, Phase::EnrollingHub);
    assert!(!step(&first.operation_id, Phase::ReplicatingCopy));
    assert_eq!(load(dir.path()).unwrap().unwrap().phase, Phase::Cancelled);

    arm(dir.path(), replace_a(), NOW).unwrap();
    assert!(!step(&first.operation_id, Phase::Completed));
    let third = arm(dir.path(), replace_a(), NOW).unwrap();
    assert!(step(&third.operation_id, Phase::SwitchingHub));
    cancel(dir.path()).unwrap();
    let withdrawn = load(dir.path()).unwrap().unwrap();
    assert_eq!(withdrawn.phase, Phase::Cancelled);
    assert_eq!(withdrawn.last_error.as_deref(), Some(MOVE_CONTINUES));

    let fourth = arm(dir.path(), replace_a(), NOW).unwrap();
    assert!(step(&fourth.operation_id, Phase::Completed));
    // The Hub moved. A late cancellation leaves that result.
    assert_eq!(cancel(dir.path()).unwrap().unwrap().phase, Phase::Completed);
    assert_eq!(load(dir.path()).unwrap().unwrap().phase, Phase::Completed);
}

#[test]
fn a_foreign_file_is_refused_and_a_cancellation_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let good = serde_json::to_value(arm(dir.path(), replace_a(), NOW).unwrap()).unwrap();
    let path = dir.path().join(FILE);
    for (field, value) in [
        ("version", serde_json::json!(2)),
        ("phase", serde_json::json!("stolen")),
        ("targetNodeId", serde_json::json!("")),
        ("replacingNodeId", serde_json::json!("laptop-c")),
        ("expiresAtMs", serde_json::json!(NOW + TTL_MS + 1)),
        ("unknown", serde_json::json!(true)),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        std::fs::write(&path, bad.to_string()).unwrap();
        let err = load(dir.path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{field}");
    }
    assert!(advance(dir.path(), "any", Phase::Completed, None).is_err());
    assert_eq!(cancel(dir.path()).unwrap(), None);
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn a_link_in_place_of_the_file_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    arm(elsewhere.path(), replace_a(), NOW).unwrap();
    let target = elsewhere.path().join(FILE);
    std::os::unix::fs::symlink(&target, dir.path().join(FILE)).unwrap();
    assert!(load(dir.path()).is_err());
    arm(dir.path(), replace_a(), NOW + 1).unwrap();
    assert_eq!(
        load(elsewhere.path()).unwrap().unwrap().created_at_ms,
        NOW,
        "the linked file is untouched"
    );
}

#[test]
fn a_computer_cannot_replace_itself() {
    let dir = tempfile::tempdir().unwrap();
    for bad in ["laptop-c", "", " laptop-a", "a\nb"] {
        let request = Request {
            replacing_node_id: Some(bad.into()),
            ..replace_a()
        };
        let err = arm(dir.path(), request, NOW).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
    }
    assert_eq!(load(dir.path()).unwrap(), None);
}
