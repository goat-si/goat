mod common;
use common::*;
use goat2_thread_store::contract::*;

#[test]
fn failure_batch_terminal_prefix_keeps_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("failure-prefix");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store.append(&id, vec![started("old", &[])]).unwrap();
    let recovery = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: Some(serde_json::from_str("\"2027-12-03T00:00:00Z\"").unwrap()),
        auto_resume: true,
        snooze: true,
        request_id: "failure".into(),
    };
    let mut finish = finished("old", RunOutcome::Failed);
    if let LogEvent::RunFinished(e) = &mut finish {
        e.initial_recovery = Some(recovery.clone());
    }
    let appended = store
        .append(&id, vec![finish, input("later", "later")])
        .unwrap();
    let at = appended.lines[0].at.clone();
    store.flush().unwrap();
    let text = log_text(dir.path(), "failure-prefix");
    let prefix: String = text
        .lines()
        .take_while(|line| !line.contains("later"))
        .map(|line| format!("{line}\n"))
        .collect();
    let reopened = tempfile::tempdir().unwrap();
    let folder = reopened.path().join("threads/failure-prefix");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("goat.jsonl"), prefix).unwrap();
    let (reopened_store, report) = open(reopened.path());
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    let card = reopened_store.card(&id).unwrap().unwrap();
    assert_eq!(card.limit_recovery, Some(recovery.clone()));
    assert_eq!(card.snoozed_until, recovery.reset_at.map(|v| v.0));
    assert_eq!(card.snoozed_at, Some(at));
}

#[test]
fn initial_recovery_rejects_inconsistent_finish() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("invalid-initial");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store.append(&id, vec![started("old", &[])]).unwrap();
    let base = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: None,
        auto_resume: false,
        snooze: false,
        request_id: "request".into(),
    };
    for recovery in [
        LimitRecovery {
            run_id: RunId::new("other"),
            ..base.clone()
        },
        LimitRecovery {
            generation: 2,
            ..base.clone()
        },
        LimitRecovery {
            request_id: String::new(),
            ..base.clone()
        },
        LimitRecovery {
            snooze: true,
            ..base.clone()
        },
    ] {
        let mut event = finished("old", RunOutcome::Failed);
        if let LogEvent::RunFinished(e) = &mut event {
            e.initial_recovery = Some(recovery);
        }
        assert!(store.append(&id, vec![event]).is_err());
    }
    let mut event = finished("old", RunOutcome::Completed);
    if let LogEvent::RunFinished(e) = &mut event {
        e.initial_recovery = Some(base);
    }
    assert!(store.append(&id, vec![event]).is_err());
    store
        .append(&id, vec![finished("old", RunOutcome::Failed)])
        .unwrap();
    assert!(store.card(&id).unwrap().unwrap().limit_recovery.is_none());
}

#[test]
fn recovery_replays_reopens_and_rejects_stale_updates() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("recovery");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store.append(&id, vec![started("old", &[])]).unwrap();
    let recovery = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: Some(serde_json::from_str("\"2026-12-03T00:00:00Z\"").unwrap()),
        auto_resume: true,
        snooze: true,
        request_id: "request-1".into(),
    };
    let arm = LimitRecoveryUpdated {
        snooze_change: None,
        run_id: RunId::new("old"),
        generation: 1,
        previous_request_id: None,
        request_id: "request-1".into(),
        recovery: Some(recovery.clone()),
    };
    assert!(
        store
            .append(&id, vec![LogEvent::LimitRecoveryUpdated(arm.clone())])
            .is_err()
    );
    store
        .append(&id, vec![finished("old", RunOutcome::Failed)])
        .unwrap();
    store
        .append(&id, vec![LogEvent::LimitRecoveryUpdated(arm.clone())])
        .unwrap();
    assert_eq!(
        replay(dir.path(), "recovery").0.limit_recovery,
        Some(recovery.clone())
    );
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(
        store.card(&id).unwrap().unwrap().limit_recovery,
        Some(recovery)
    );
    let cancel = LimitRecoveryUpdated {
        snooze_change: None,
        run_id: RunId::new("old"),
        generation: 1,
        previous_request_id: Some("request-1".into()),
        request_id: "cancel-1".into(),
        recovery: None,
    };
    store
        .append(&id, vec![LogEvent::LimitRecoveryUpdated(cancel)])
        .unwrap();
    assert!(
        store
            .append(&id, vec![LogEvent::LimitRecoveryUpdated(arm.clone())])
            .is_err()
    );
    let mut stale_generation = arm.clone();
    stale_generation.generation = 2;
    assert!(
        store
            .append(&id, vec![LogEvent::LimitRecoveryUpdated(stale_generation)])
            .is_err()
    );
    store
        .append(
            &id,
            vec![started("new", &[]), finished("new", RunOutcome::Failed)],
        )
        .unwrap();
    assert!(store.card(&id).unwrap().unwrap().limit_recovery.is_none());
    assert!(
        store
            .append(&id, vec![LogEvent::LimitRecoveryUpdated(arm)])
            .is_err()
    );
    assert!(replay(dir.path(), "recovery").0.limit_recovery.is_none());
}

#[test]
fn recovery_checkpoint_survives_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let options = || goat2_thread_store::StoreOptions {
        compact_bytes: 8192,
        ..Default::default()
    };
    let id = tid("compact-recovery");
    let (store, _) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![started("old", &[]), finished("old", RunOutcome::Failed)],
        )
        .unwrap();
    store
        .append(&id, vec![input("large", &"x".repeat(10000))])
        .unwrap();
    let recovery = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: None,
        auto_resume: false,
        snooze: false,
        request_id: "manual".into(),
    };
    store
        .append(
            &id,
            vec![LogEvent::LimitRecoveryUpdated(LimitRecoveryUpdated {
                snooze_change: None,
                run_id: recovery.run_id.clone(),
                generation: 1,
                previous_request_id: None,
                request_id: "manual".into(),
                recovery: Some(recovery.clone()),
            })],
        )
        .unwrap();
    store.flush().unwrap();
    drop(store);
    let hot = log_text(dir.path(), "compact-recovery");
    let checkpoint: serde_json::Value = serde_json::from_str(hot.lines().nth(1).unwrap()).unwrap();
    assert_eq!(checkpoint["type"], "checkpoint");
    assert_eq!(checkpoint["v"], 4);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(dir.path().join("threads/compact-recovery/card.json")).unwrap();
    let (store, report) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    assert_eq!(
        store.card(&id).unwrap().unwrap().limit_recovery,
        Some(recovery)
    );
}

#[test]
fn initial_recovery_and_snooze_survive_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let options = || goat2_thread_store::StoreOptions {
        compact_bytes: 8192,
        ..Default::default()
    };
    let id = tid("initial-checkpoint");
    let (store, _) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store.append(&id, vec![started("old", &[])]).unwrap();
    let recovery = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: Some(serde_json::from_str("\"2027-12-03T00:00:00Z\"").unwrap()),
        auto_resume: true,
        snooze: true,
        request_id: "initial".into(),
    };
    let mut finish = finished("old", RunOutcome::Failed);
    if let LogEvent::RunFinished(e) = &mut finish {
        e.initial_recovery = Some(recovery.clone());
    }
    store
        .append(&id, vec![input("large", &"x".repeat(10000))])
        .unwrap();
    let at = store.append(&id, vec![finish]).unwrap().lines[0].at.clone();
    store.flush().unwrap();
    drop(store);
    let hot = log_text(dir.path(), "initial-checkpoint");
    assert!(hot.contains("\"type\":\"checkpoint\""));
    let checkpoint: serde_json::Value = hot
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|line| line["type"] == "checkpoint")
        .unwrap();
    assert_eq!(checkpoint["v"], 5);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(dir.path().join("threads/initial-checkpoint/card.json")).unwrap();
    let (store, report) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    let card = store.card(&id).unwrap().unwrap();
    assert_eq!(card.limit_recovery, Some(recovery.clone()));
    assert_eq!(card.snoozed_until, recovery.reset_at.map(|v| v.0));
    assert_eq!(card.snoozed_at, Some(at));
}
