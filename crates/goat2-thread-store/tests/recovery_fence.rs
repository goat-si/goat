mod common;
use common::*;
use goat2_thread_store::contract::*;

#[test]
fn enhanced_fence_survives_new_run_restart_and_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let options = || goat2_thread_store::StoreOptions {
        compact_bytes: 8192,
        ..Default::default()
    };
    let id = tid("fence");
    let (store, _) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store.append(&id, vec![started("old", &[])]).unwrap();
    let mut finish = finished("old", RunOutcome::Failed);
    if let LogEvent::RunFinished(e) = &mut finish {
        e.initial_recovery = Some(LimitRecovery {
            run_id: RunId::new("old"),
            generation: 1,
            reset_at: None,
            auto_resume: false,
            snooze: false,
            request_id: "first".into(),
        });
    }
    assert_eq!(store.append(&id, vec![finish]).unwrap().lines[0].v, 5);
    store
        .append(
            &id,
            vec![started("new", &[]), finished("new", RunOutcome::Completed)],
        )
        .unwrap();
    store.flush().unwrap();
    drop(store);
    let (store, report) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    assert!(store.card(&id).unwrap().unwrap().limit_recovery.is_none());
    store
        .append(&id, vec![input("large", &"x".repeat(10000))])
        .unwrap();
    store.flush().unwrap();
    drop(store);
    let hot = log_text(dir.path(), "fence");
    let checkpoint = hot
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|line| line["type"] == "checkpoint")
        .unwrap();
    assert_eq!(checkpoint["v"], 5);
    assert_eq!(checkpoint["fold"]["enhancedRecoverySeen"], true);
    let card: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/fence/card.json")).unwrap())
            .unwrap();
    assert_eq!(card["v"], 5);
    let (store, report) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    assert!(store.card(&id).unwrap().unwrap().limit_recovery.is_none());
}

#[test]
fn snooze_ownership_and_card_move_in_one_record_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("snooze-prefix");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store.append(&id, vec![started("old", &[])]).unwrap();
    let mut recovery = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: Some(serde_json::from_str("\"2027-12-03T00:00:00Z\"").unwrap()),
        auto_resume: false,
        snooze: false,
        request_id: "initial".into(),
    };
    let mut finish = finished("old", RunOutcome::Failed);
    if let LogEvent::RunFinished(e) = &mut finish {
        e.initial_recovery = Some(recovery.clone());
    }
    store.append(&id, vec![finish]).unwrap();
    recovery.snooze = true;
    recovery.request_id = "owned".into();
    let deadline = recovery.reset_at.as_ref().unwrap().0.clone();
    let update = LimitRecoveryUpdated {
        run_id: recovery.run_id.clone(),
        generation: 1,
        previous_request_id: Some("initial".into()),
        request_id: "owned".into(),
        recovery: Some(recovery.clone()),
        snooze_change: Some(SnoozeChange {
            snoozed_until: Some(Some(deadline.clone())),
            ..Default::default()
        }),
    };
    let mut invalid = update.clone();
    invalid.snooze_change.as_mut().unwrap().snoozed_until =
        Some(Some("2028-01-01T00:00:00Z".into()));
    assert!(
        store
            .append(&id, vec![LogEvent::LimitRecoveryUpdated(invalid)])
            .is_err()
    );
    assert_eq!(
        store
            .append(&id, vec![LogEvent::LimitRecoveryUpdated(update)])
            .unwrap()
            .lines[0]
            .v,
        5
    );
    store.flush().unwrap();
    drop(store);
    let (store, report) = open(dir.path());
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    let card = store.card(&id).unwrap().unwrap();
    assert_eq!(card.snoozed_until.as_deref(), Some(deadline.as_str()));
    assert!(card.limit_recovery.unwrap().snooze);
    recovery.snooze = false;
    recovery.request_id = "person".into();
    let update = LimitRecoveryUpdated {
        run_id: recovery.run_id.clone(),
        generation: 1,
        previous_request_id: Some("owned".into()),
        request_id: "person".into(),
        recovery: Some(recovery),
        snooze_change: Some(SnoozeChange {
            snoozed_until: Some(Some(deadline.clone())),
            snoozed_at: Some(Some("2026-12-05T00:00:00Z".into())),
            ..Default::default()
        }),
    };
    store
        .append(&id, vec![LogEvent::LimitRecoveryUpdated(update)])
        .unwrap();
    store.flush().unwrap();
    drop(store);
    let (store, report) = open(dir.path());
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    let card = store.card(&id).unwrap().unwrap();
    assert_eq!(card.snoozed_until.as_deref(), Some(deadline.as_str()));
    assert_eq!(card.snoozed_at.as_deref(), Some("2026-12-05T00:00:00Z"));
    assert!(!card.limit_recovery.unwrap().snooze);
}
