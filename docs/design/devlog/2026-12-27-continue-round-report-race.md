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

## Verification

Observed 2026-12-27 on Linux. Fix commit `84d69ed1468`; the commit after it changes only this entry.

- Tests on the baseline's production code, `cargo test -p goat2-host-mcp-dispatch --locked --lib
  continue_round_report`: 2 failed with the reported message, 1 passed (the keyed retry, a guard).
- Same command with the fix: 3 passed.
- `cargo test -p goat2-host-mcp-dispatch --locked`: 848 passed, 1 ignored, plus 2 passed in
  `remote_mcp_keyed_write`.
- `cargo test -p goat2-host --test remote_dispatch_pen2 --locked`: 152 passed. The test from the brief then
  passed 20 of 20 single runs. The first attempt did not link (`-lstdc++` not found on that machine) and
  ran after `LIBRARY_PATH` named the installed GCC 13 folder.
- `cargo clippy -p goat2-host-mcp-dispatch --all-targets --locked -- -D warnings`, `cargo fmt --all -- --check`,
  `pnpm check:ratchets` (no ceiling raised) and `node scripts/check-discipline.ts origin/goat2 HEAD`: clean.
- Independent review (`gpt-6.1-terra`, xhigh) of `84d69ed1468`: 0 P0, 0 P1, one P2 (this section was missing).

NOT RUN: `cargo test --workspace`, the other `goat2-host` test targets, macOS and Windows, load runs, a
packaged app against a live host.

## Open

- In the same window `thread.send` and a person's message send their input without a new `child.started`, so
  the parent's fold does not count that round after the last report lands. Not changed here.
