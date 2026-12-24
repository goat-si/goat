# Issue #7237 items 1 and 3: bulk thread cleanup and updates on always-busy machines

## Goal
1. A person, the CLI or a coordinating thread removes the finished threads under a parent in one step, sees first what
   would be lost, and gets an answer for every thread.
3. A machine whose threads never stop still takes its updates, only when its owner opted in.
Items 2 and 4 are PR #7250. Closing board files before a delete on Windows (#7234) is a separate PR.

## Baseline (`b27963d2f4`, read from code)
1. `goat2-host-core/src/core/actor/handle.rs` `Msg::DeleteIdle` decides busy and linked children inside the thread's actor,
   and `Host::delete_idle_thread_maybe_receipt` reserves the parent against new children. One delete is already safe.
   Nothing deletes more than one thread, and nothing looks at the thread's worktree.
2. `mcp/part5_ops.rs` `authorize_thread_delete_caller`: only a bot may call `thread.delete`. A coordinating thread cannot
   delete its own workers.
3. `worktree/inventory_core.rs` has the facts wanted here (`dirty_count`, `ahead_count` = commits on no remote) and
   `unsaved_work`, which decides whether they exist only in that folder.
4. `goat2-fleet/src/auto_update.rs` `plan_round` answers `Wait::Busy` for as long as one thread works. The runner words it
   "Waiting for N running threads to finish". No bound.
5. Desktop: `DesktopUpdates.deferInstall("policy")` waits for zero running threads, also without a bound. The backend's
   `personAway` repeats the check.
6. `swapHelperScript.ts` waits up to 900 s for the app to exit. A quit that hangs leaves a machine nobody watches without
   an update and with a half-closed app for 15 minutes.
7. Limits: host-core 87,958 of 88,000 production lines, `DesktopUpdates.ts` 1,000 of 1,000 lines, prompt budget 15,122
   of 15,129 bytes, desktop boot chunk 279 bytes free. Web entry has little headroom.

## Class
C4: deletes user data, adds a wire frame, an MCP path and a host setting. Full plan, independent plan audit, independent
code review, negative cases.

## Decisions: bulk cleanup
- **A1 One frame, `delete_finished_threads`** `{reqId, clientRequestId, threadId, machine?, threadIds?, includeUnsaved?}`.
  `threadId` is the parent and is never deleted. Without `threadIds` it only reads: every descendant with what would
  happen. With `threadIds` (1 to 50) it deletes exactly those. A caller can therefore never delete a thread it did not name.
- **A2 Descendants** follow the relation the delete guard uses (`is_owned_child_or_launch`), so nothing that would block the parent
  is missed. Depth first, children before parents, iterative, safe on cycles. Remote children are not listed.
- **A3 Kept, always:** running, queued, starting, live subagents or background work, open questions or resends, queued input,
  no finished run yet, pinned, bots, and a thread with a kept descendant. Each has a reason code.
- **A4 Unsaved work.** For each worktree folder used only by descendants: uncommitted files and commits on no remote, with
  `unsaved_work` deciding. Unreadable counts as unsaved. Such threads are kept unless `includeUnsaved` is set. The
  folder itself is never removed by this command. A folder that a thread outside the group also uses is not at risk.
- **A5 Checked again at delete time.** State and worktree are read again for each thread right before its delete, then
  `delete_idle_thread_maybe_receipt` decides under the actor. 7-day recovery is unchanged.
- **A6 One failure never ends the batch.** Each thread answers `deleted`, `kept` or `failed` with the host's message. A
  failed thread keeps its ancestors (`has_kept_child`), siblings go on.
- **A7 Time.** Preview reads folders 8 at a time, each with a 10 s limit; a folder past its limit is "could not be read". At most
  500 rows, leaves first, with `more`. Clients delete in batches of 50, which gives progress and a Stop button.
- **A8 Where.** Pure planning in `goat2-host-ports/src/thread_actions/cleanup.rs`, host part in
  `goat2-host-mcp-dispatch/src/mcp/thread_cleanup.rs`. Host-core only routes the frame in the branch `offload_thread` already uses.
- **A9 MCP `thread.delete_finished`** `{confirm?, threadIds?, clientRequestId}`: the caller's own descendants only, any thread
  kind. Without `confirm` it reads. With it, one human approval names the count and titles and is bound to the exact
  ids. Unsaved work is never deletable here; the answer says to push it or to ask the person. Outside clients are refused.
- **A10 CLI** `goat2 thread delete-finished <thread_id> [--include-unsaved] [--yes] [--json]`. Without `--yes` it only prints the
  list. Exit 1 when a thread failed.
- **A11 Web.** Row menu and palette item "Delete finished threads below…" on a thread with children. A lazily loaded dialog:
  summary, checkbox rows for what can go, a warning group naming each folder with its counts (unchecked, each one
  its own choice), and what is kept with the reason. Then progress with Stop, then failures by name. Focus starts on Cancel.
- **A12 Other machines.** Forwarded over Pen 2 behind a new peer capability and `ManageThreads`, like `offload_thread`. An older owner
  answers "update GOAT 2 there" before anything is sent. Phones: local UI only for now.

## Decisions: updates
- **B1 Setting `automaticUpdateWindow: {startMinute, endMinute} | null`** in host settings, local time, default null. 30 minutes or
  longer, may cross midnight. A person's setting: only the local UI's `update_settings` changes it, not agents or phones.
- **B2 Host rounds.** Inside the window `plan_round` no longer waits for running threads: admission closes at once
  (`hold_new_work_now`, the "Force update now" hold) and the server updater gets `--interrupt-running`. Unknown activity
  still waits. OpenCodex ordering between Home and Children is unchanged.
- **B3 One interruption per version.** A target that failed once waits for idle again, so a bad release cannot stop work repeatedly.
- **B4 Desktop** reads the same setting from `<dataDir>/settings.json` each minute (`updates/updateWindow.ts`), so it works
  with every window closed. Inside the window a ready update installs with `{automatic, force}` for the policies
  `restart-when-idle` and `install-on-quit`, never `paused`. It still waits until the person has been away for 5 minutes, and never
  overrides an explicit "when work finishes". One attempt per version and window.
- **B5 What stops.** The control says that running threads are stopped and not continued by themselves. Workers already report
  `interrupted_by_restart` to their parent, which wakes it. Automatic continuation is left out: it would send
  prompts in a person's name.
- **B6 Bounded quit.** An automatic install arms a 60 s limit when it asks the app to quit. Past it the app exits. The
  helper of an automatic install waits 180 s, not 900. Cancelling the hand-off disarms it.
- **B7 UI.** One select under the two automatic-update switches: "Wait until idle" or an hour, for example "04:00 to 05:00".

## Budgets
Host-core: about +25 lines (routing, settings, adapter), paid by moving `fleet_states` row logic to `goat2-host-service`. Net 0
or less. `DesktopUpdates.ts`: the scheduler lives in its own file; lines are freed by moving the wait helper out.

## Tests written first
- Ports: order, cycles, each keep reason, kept ancestors, shared folders, 500-row cap.
- Dispatch with a real store and git: preview deletes nothing; dirty, unpushed and unreadable folders are kept; `includeUnsaved`;
  work that starts after the preview; an injected failure in the middle; ids outside the group refused; MCP authorization and approval binding.
- Fleet and service: outside, inside and across midnight; first attempt only; unknown activity; no setting means today's behaviour.
- Desktop: window on and off, paused, person present, explicit wait, one attempt; quit limit fires, and is disarmed on cancel.
- Web: menu, dialog states, batches, stop, failure list; select saves and clears. Playwright in Light and Dark.
- Contracts: fixtures, round trip, older settings file.
