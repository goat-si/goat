//! Which projects manage a scheduled task and which folder it keeps: the one rule behind every
//! `schedule.*` path and the app's schedule commands (#7236).

use super::{ScheduleError, TaskRecord};

impl TaskRecord {
    /// Whether a thread of `project_id` may change, run and delete this task: it is the task's
    /// project, or the one the task was made from. Who may create a task may therefore manage it,
    /// until its own project binds it to a thread of its own.
    pub fn manageable_from(&self, project_id: &str) -> bool {
        self.project_id == project_id || self.creator_project_id.as_deref() == Some(project_id)
    }

    /// Refuses a caller whose project does not manage this task. No caller project: the person's
    /// own app or a full peer, which reach every task.
    pub fn check_caller(&self, caller_project_id: Option<&str>) -> Result<(), ScheduleError> {
        match caller_project_id {
            Some(caller) if !self.manageable_from(caller) => {
                Err(ScheduleError::PermissionDenied(format!(
                    "scheduled task '{}' belongs to a different project",
                    self.id
                )))
            }
            _ => Ok(()),
        }
    }
}

/// The folder a new task keeps from `thread_cwd`, the folder of the thread it is bound to or made
/// from. A task that names a project and is bound to no thread keeps none: its runs start in that
/// project's folder, looked up at each run.
pub fn creator_folder(
    project_named: bool,
    bound: bool,
    thread_cwd: Option<String>,
) -> Option<String> {
    thread_cwd.filter(|_| bound || !project_named)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduled_tasks::{CreateTaskRequest, ScheduledTaskService};

    #[test]
    fn only_an_unbound_task_that_names_a_project_drops_the_threads_folder() {
        let cwd = || Some("/a".to_owned());
        assert_eq!(creator_folder(true, false, cwd()), None);
        assert_eq!(creator_folder(true, true, cwd()), cwd());
        assert_eq!(creator_folder(false, false, cwd()), cwd());
        assert_eq!(creator_folder(false, true, None), None);
    }

    #[test]
    fn the_project_a_task_was_made_from_is_kept_across_changes_and_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let make = |project: &str, from: Option<&str>| CreateTaskRequest {
            project_id: project.into(),
            title: "t".into(),
            prompt: "p".into(),
            creator_project_id: from.map(str::to_owned),
            ..Default::default()
        };
        let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
        let id = svc
            .create_task(make("b", Some("a")))
            .unwrap()
            .scheduled_task_id;
        let own = svc.create_task(make("a", Some("a"))).unwrap();
        svc.create_task(make("b", None)).unwrap();
        svc.set_task_timing(&id, Some("a"), Default::default())
            .unwrap();
        drop(svc);

        let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
        let task = svc.get_task(&id).unwrap().unwrap();
        assert!(task.check_caller(Some("a")).is_ok());
        assert!(task.check_caller(Some("b")).is_ok());
        assert!(task.check_caller(None).is_ok());
        assert!(matches!(
            task.check_caller(Some("c")),
            Err(ScheduleError::PermissionDenied(_))
        ));
        let mine: Vec<_> = (svc.list_manageable_tasks("a").unwrap().into_iter())
            .map(|t| t.scheduled_task_id)
            .collect();
        assert_eq!(mine.len(), 2);
        assert!(mine.contains(&id) && mine.contains(&own.scheduled_task_id));
        assert_eq!(svc.list_manageable_tasks("b").unwrap().len(), 2);
        assert!(svc.list_manageable_tasks("c").unwrap().is_empty());
    }
}
