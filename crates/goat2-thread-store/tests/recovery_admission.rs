mod common;
use common::*;
use goat2_thread_store::contract::*;

#[test]
fn continuation_consumes_recovery_in_the_input_line() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("admission");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![started("old", &[]), finished("old", RunOutcome::Failed)],
        )
        .unwrap();
    let recovery = LimitRecovery {
        run_id: RunId::new("old"),
        generation: 1,
        reset_at: None,
        auto_resume: false,
        snooze: false,
        request_id: "armed".into(),
    };
    store
        .append(
            &id,
            vec![LogEvent::LimitRecoveryUpdated(LimitRecoveryUpdated {
                snooze_change: None,
                run_id: recovery.run_id.clone(),
                generation: 1,
                previous_request_id: None,
                request_id: "armed".into(),
                recovery: Some(recovery),
            })],
        )
        .unwrap();
    let before = std::fs::read(log_path(dir.path(), "admission")).unwrap();
    let LogEvent::InputAccepted(mut accepted) = input("wake", "Continue where you left off.")
    else {
        unreachable!()
    };
    accepted.from = InputSource::System;
    accepted.created_by = Some(Actor::System);
    accepted.creation_source = Some(CreationSource::Server);
    let mut value = serde_json::to_value(accepted).unwrap();
    value["limitRecoveryConsumed"] = serde_json::json!({"runId":"old","generation":1,"previousRequestId":"armed","requestId":"consumed","recovery":null});
    let accepted: InputAccepted = serde_json::from_value(value).unwrap();
    let mut forged = accepted.clone();
    forged.from = InputSource::User;
    assert!(
        store
            .append(&id, vec![LogEvent::InputAccepted(forged)])
            .is_err()
    );
    let mut stale = accepted.clone();
    stale
        .limit_recovery_consumed
        .as_mut()
        .unwrap()
        .previous_request_id = Some("wrong".into());
    assert!(
        store
            .append(&id, vec![LogEvent::InputAccepted(stale)])
            .is_err()
    );
    store
        .append(&id, vec![LogEvent::InputAccepted(accepted.clone())])
        .unwrap();
    assert!(store.card(&id).unwrap().unwrap().limit_recovery.is_none());
    assert!(
        store
            .append(&id, vec![LogEvent::InputAccepted(accepted.clone())])
            .is_err()
    );
    store.flush().unwrap();
    let after = std::fs::read(log_path(dir.path(), "admission")).unwrap();
    store
        .append(
            &id,
            vec![started("next", &[]), finished("next", RunOutcome::Failed)],
        )
        .unwrap();
    store.flush().unwrap();
    let checkpointed = std::fs::read(log_path(dir.path(), "admission")).unwrap();
    drop(store);
    for (bytes, armed, queued) in [
        (before, true, 0),
        (after, false, 1),
        (checkpointed, false, 1),
    ] {
        let reopened_dir = tempfile::tempdir().unwrap();
        let path = log_path(reopened_dir.path(), "admission");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
        let (reopened, report) = open(reopened_dir.path());
        assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
        assert_eq!(
            reopened
                .card(&id)
                .unwrap()
                .unwrap()
                .limit_recovery
                .is_some(),
            armed
        );
        let (_, fold) = replay(reopened_dir.path(), "admission");
        assert_eq!(fold.queued_inputs.len(), queued);
        if !armed {
            assert!(
                reopened
                    .append(&id, vec![LogEvent::InputAccepted(accepted.clone())])
                    .is_err()
            );
        }
    }
}
