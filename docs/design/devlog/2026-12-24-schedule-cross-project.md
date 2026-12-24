# Scheduled tasks across projects

## Goal

A schedule made from a thread of project A for project B runs in B's folder, as one made in the app does, and
the thread that made it can list, run, change and delete it (issue #7236).

## Baseline & Audit Evidence

Baseline `6e566d5b85` (2026-12-24).

- Observed (red tests on the baseline): a run of a task made with `schedule.create {projectId: B, bindToCurrentThread: false}`
  from A started in A's folder with `projectId` B. The app's `create_scheduled_task` started in B's.
- Read in code: `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/schedules.rs:324` always stored the calling thread's folder as
  `creator_cwd`, and `crates/goat2-host-scheduler/src/runner/thread_defaults.rs:33` prefers that folder to the project's.
  The app stores no folder for an unbound task.
- Read in code: the "belongs to a different project" check was copied nine times and compared only the task's project,
  while `schedule.create` accepted any registered project.

| Entry point | Folder with `projectId` and no `cwd` | Result |
|---|---|---|
| `schedule.create` | the caller's | fixed |
| `create_scheduled_task` (app) | the project's | unchanged |
| `schedule.create` with `host` | the project's, stored at creation | now looked up at each run, as the app's |
| `thread.launch` | the project's; the caller's when `projects.json` cannot be read | refused with `projects_unavailable` |
| `thread.start`, `task.create` | take no `projectId`; a `cwd` files the child under the project that holds it | unchanged |

## Decisions

- **Folder.** A task keeps a thread's folder only when it is bound to that thread or names no project
  (`scope::creator_folder`). Otherwise each run looks the project's folder up.
  A task bound at creation and unbound later keeps that folder, which is one of its own project.
- **Tasks stored before the fix** (no `creator_project_id`). A stored folder held by another registered project gives
  way to the task's own project at run time, for runs and gate scripts. A stored folder that no project holds is
  kept, because a thread of the project may work in one. Known limit: with the home folder registered as a project,
  such an old task made in a linked worktree under it moves to its project's main checkout, because the home
  project is found first. New tasks are not checked, so they are not affected.
- **Unknown folder.** A run of a task whose project was deleted, or while `projects.json` cannot be read, fails on the
  task's record before its gate starts, where it used the host's default folder.
- **Who manages a task.** The task's project, or the project it was made from (`TaskRecord::check_caller`). Worktree
  tools already reach a caller's own project and those of threads it started. Opening every project's tasks to every
  thread would let an agent delete schedules a person made elsewhere, and refusing cross-project creation would
  remove what the reporter uses. The claim of the project it was made from ends when the task's own project binds
  it to a thread, so nobody outside writes into that thread on a timer. The thread a `freshSession` task makes for
  itself on its first run does not count. `schedule.list` without `projectId` returns exactly the tasks the thread manages.
- **Binding.** `bindToCurrentThread: true` is refused for a task of another project on update, as on create.
- **Storage.** A new nullable column `creator_project_id`, set on every new task. Tasks from before it have none, so those made across projects
  stay manageable only from their own project and the app. Webhook transfer between machines does not carry it.
- `schedule.*` takes no `cwd`, so it has no `projectId` and `cwd` pair to compare. `thread.launch` already refuses a mismatch.

## Review

Independent review (Opus 5.6, high) of the first commit: 0 P0, 0 P1, 3 P2, 3 P3. Fixed: the worktree under a
registered home folder, the default folder for a deleted project, the maker writing into a thread another project
bound, the `schedule.test_filter` guide and this entry. Not taken: a test that opens a database without the new
column, because `crates/goat2-host-scheduler/src/cadence_tests.rs` already opens and reads one.

## Proofs

See the pull request for the commands and counts run on its head.

## Open

- `thread.start` with `isolation: "worktree"` and a `cwd` in another repository still bases the child on the parent's
  branch name (`child_worktree_strategy`), read in code and not reproduced. It is a branch, not a folder, so it is left out.
- #7237 is left for its own change.
