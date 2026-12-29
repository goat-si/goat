mod common;

use common::*;
use goat2_thread_store::contract::*;

#[test]
fn persistence_pause_survives_restart_and_clear_invalidates_it() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        let mut thread = created("t", "/w");
        thread.engine.model_selection.options = Some(vec![ProviderOptionSelection {
            id: "persistenceMode".into(),
            value: ProviderOptionSelectionValue::Flag(true),
        }]);
        store.create_thread(Some(t.clone()), thread).unwrap();
        let mut end = finished("r1", RunOutcome::Interrupted);
        if let LogEvent::RunFinished(event) = &mut end {
            event.stopped_by = Some(serde_json::from_str(r#""persistence_pause""#).unwrap());
        }
        store
            .append(
                &t,
                vec![
                    input("i1", "x"),
                    started("r1", &["i1"]),
                    accepted("r1"),
                    end,
                ],
            )
            .unwrap();
    }
    let (store, _) = open(dir.path());
    let pause = || {
        serde_json::to_value(store.card(&t).unwrap().unwrap()).unwrap()["persistencePausedRunId"]
            .clone()
    };
    assert_eq!(pause(), "r1");
    assert_eq!(
        serde_json::to_value(replay(dir.path(), "t").0).unwrap()["persistencePausedRunId"],
        "r1"
    );
    store
        .append(
            &t,
            vec![LogEvent::SessionCleared(SessionCleared {
                reason: SessionClearReason::UserClear,
                cleared_by: None,
            })],
        )
        .unwrap();
    assert!(pause().is_null());
}

#[test]
fn only_a_matching_pause_can_be_continued_and_a_new_input_supersedes_it() {
    for (stopper, enabled, expected) in [
        (StoppedBy::Person, true, false),
        (StoppedBy::PersistencePause, false, false),
        (StoppedBy::PersistencePause, true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let t = tid("t");
        let mut thread = created("t", "/w");
        thread.engine.model_selection.options = Some(vec![ProviderOptionSelection {
            id: PERSISTENCE_MODE_OPTION.into(),
            value: ProviderOptionSelectionValue::Flag(enabled),
        }]);
        store.create_thread(Some(t.clone()), thread).unwrap();
        let mut end = finished("r", RunOutcome::Interrupted);
        if let LogEvent::RunFinished(event) = &mut end {
            event.stopped_by = Some(stopper);
        }
        store
            .append(
                &t,
                vec![input("i", "work"), started("r", &["i"]), accepted("r"), end],
            )
            .unwrap();
        let paused = || store.card(&t).unwrap().unwrap().persistence_paused_run_id;
        assert_eq!(paused(), expected.then(|| RunId::new("r")));
        store.append(&t, vec![input("next", "new task")]).unwrap();
        assert_eq!(paused(), None);
    }
}
