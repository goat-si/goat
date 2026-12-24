use super::*;
use crate::scheduled_tasks::agent_rules::{allow_agent_delete, allow_agent_update};
use crate::scheduled_tasks::{CreateTaskRequest, StoredSchedule, UpdateTaskRequest};
use goat2_contracts::RuntimeMode;

fn request(thread: Option<&str>, gate: Option<&str>) -> CreateTaskRequest {
    CreateTaskRequest {
        project_id: "default".into(),
        title: "Routine".into(),
        prompt: "Look".into(),
        enabled: true,
        bound_thread_id: thread.map(str::to_owned),
        schedule: StoredSchedule::Interval { every_ms: 60_000 },
        creator_runtime_mode: Some(RuntimeMode::FullAccess),
        gate_script: gate.map(str::to_owned),
        ..Default::default()
    }
}

#[test]
fn one_pause_turns_off_every_routine_of_the_thread_and_no_other() {
    let service = ScheduledTaskService::in_memory(None).unwrap();
    let add = |thread| {
        let view = service.create_task(request(thread, None)).unwrap();
        view.scheduled_task_id
    };
    let (first, second) = (add(Some("a")), add(Some("a")));
    let others = [add(Some("b")), add(None)];
    let thread = ThreadId::new("a");
    let mut paused = service.pause_thread_automations(&thread).unwrap();
    let mut expected = [first.clone(), second.clone()];
    // Both were made in the same millisecond, which leaves their order open.
    paused.sort();
    expected.sort();
    assert_eq!(paused, expected);
    for id in [first, second] {
        let task = service.get_task(&id).unwrap().unwrap();
        assert!(!task.enabled);
        assert_eq!(task.next_run_at_ms, None);
    }
    for id in others {
        assert!(service.get_task(&id).unwrap().unwrap().enabled);
    }
    // Pressed twice: nothing is left to pause.
    assert!(
        service
            .pause_thread_automations(&thread)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_agent_pauses_a_gated_routine_before_it_removes_the_gate() {
    let service = ScheduledTaskService::in_memory(None).unwrap();
    let view = service.create_task(request(None, Some("exit 1"))).unwrap();
    let id = view.scheduled_task_id;
    let update = |enabled, gate_script| UpdateTaskRequest {
        id: id.clone(),
        enabled,
        gate_script,
        ..Default::default()
    };
    let apply =
        |req| service.update_task_checked(req, |task, req| allow_agent_update(task, req, true));
    let delete = || service.delete_task_checked(&id, None, |task| allow_agent_delete(task, true));

    assert!(matches!(delete(), Err(ScheduleError::Conflict(_))));
    for gone in [None, Some("  ".to_owned())] {
        let refused = apply(update(None, Some(gone)));
        assert!(matches!(refused, Err(ScheduleError::Conflict(_))));
    }
    // Another script is a change of the condition, not its removal.
    apply(update(None, Some(Some("exit 0".into())))).unwrap();
    apply(update(Some(false), None)).unwrap();
    apply(update(None, Some(None))).unwrap();
    assert!(delete().unwrap());
}
