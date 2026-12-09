use super::*;
use crate::store::LaneAStore;

#[tokio::test]
async fn late_start_gate_binding_preserves_stopping_run() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let id = ThreadId::new("late-gate-caller");
    let run = RunId::new("late-gate-run");
    let permit = host
        .inner
        .sched
        .acquire(sched::Priority::Human)
        .await
        .unwrap();
    host.open_start_gate(&id, &run, 1, permit.slot(), Default::default());
    host.runtime_update(&id, |rt| rt.stopping = true);
    host.bind_start_gate(&id, 1, &run, "late-gate-turn");
    let runtime = host.runtime_of(&id).unwrap();
    assert_eq!(runtime.active_run.as_ref(), Some(&run));
    assert!(runtime.stopping, "late TurnStarted cleared Stop");
    host.refuse_start_gate(&id, &run); // the engine then declines the start it announced
    assert!(
        host.runtime_of(&id).unwrap().active_run.is_none(),
        "declined run stayed active"
    );
}
