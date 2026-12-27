# continueFrom racing the parent's record of the last round

## Goal

A review round continued right after the last one ended (`task.create` with `continueFrom`) starts, or
answers a refusal the caller can retry. It never fails with a non-retryable `Internal` error.

## Baseline & Audit Evidence

Baseline `655ed95c9da`, 2026-12-27.

- Reported (thread brief): `task_create_and_thread_start_parity_worktree_role_continue_from_and_machine`
  failed at times with `invalid event: child thr_... is already running`.
- Observed: the new tests fail on the baseline with that message, `code: Internal`, `retryable: false`.
- Inferred from code: the child's actor sends its result to the parent's actor
  (`crates/goat2-host-core/src/core/actor/finish.rs`, `after_run`), which appends `child.reported`. The
  child's runtime can be idle before that line exists. `continue_child_round` read only the runtime, and the
  store refuses `child.started` while `running_child_ids` holds the child
  (`crates/goat2-thread-store/src/store/compact.rs`).

## Decisions

- Wait on card updates, up to 2 s, before any check and before the parent's fence. The parent's actor takes
  the same fence when a run ends, so a wait under it could hold up the report.
- Check the fold again under the registration lock and before the first write. Still counted: `thread_busy`,
  `retryable: true`, nothing written.
- A keyed retry whose own `child.started` is on the log but whose input is not still sends the input. It can
  wait out the 2 s first.
- Other writers of `child.started`: `thread.send` (`mcp_ops/thread_send.rs`) and a person's message to a child
  (`actor/accept.rs`) skip the line when the fold still counts the child, so they do not raise this error.
  `thread.start` writes it for a new child, or on a replay only when the log has none. Forks and UI-made
  children write it once for a new thread.

## Open

- In the same window `thread.send` and a person's message send their input without a new `child.started`, so
  the parent's fold does not count that round after the last report lands. Not changed here.
