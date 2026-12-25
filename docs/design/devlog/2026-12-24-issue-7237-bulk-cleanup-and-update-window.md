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
- **A1 One frame, `delete_finished_threads`** `{reqId, clientRequestId, threadId, machine?, cursor?, threads?, includeUnsaved?}`.
  `threadId` is the parent and is never deleted. Without `threads` it only reads. With `threads` (1 to 50 of `{threadId, seq}` from
  the preview) it deletes exactly those, and only while each is still at that `seq`.
- **A2 Descendants** are workers and launched threads that the sidebar still shows below the parent. One a person moved away is listed
  as kept (`moved_elsewhere`) and not followed, because it still blocks deleting the parent. Children before parents,
  iterative, safe on cycles. Remote children are not listed.
- **A3 Kept, always:** running, queued, starting, live subagents or background work, open questions or resends, queued or held
  input, no finished run yet, pinned, bots, and a thread with a kept descendant. Each has a reason code.
- **A4 Unsaved work.** For each worktree folder: local files, ignored ones included unless they are build output
  (`local_changes` with `any-local-files`), and commits on no remote and no third branch, read for the branch checked out there now and for
  the thread's own (an agent may have switched). A folder that exists and cannot be read
  counts as unsaved. A folder that is gone has nothing left to lose. Such threads are kept unless `includeUnsaved`
  is set. A folder counts as shared only with a thread outside the group that is not archived.
- **A4a The folder afterwards.** Storage cleanup removes a folder no thread uses, and its snapshot has no ignored files. A folder with
  local files whose deleted thread can still be restored is therefore kept by cleanup for those 7 days. Without
  recovery (`GOAT2_SOFT_DELETE_RECEIPTS=0`) `includeUnsaved` is refused, and every surface says the delete is permanent.
- **A5 Checked at the moment of deletion.** The thread's `last_seq` is read before its state and folder, and the actor refuses the
  delete when it moved. A run, message, pin or question in between changes it.
- **A6 One failure never ends the batch.** Each thread answers `deleted`, `kept`, `failed` or `not_reached`. A failed thread keeps its
  ancestors (`has_kept_child`), siblings go on.
- **A7 Time.** One request works for at most 8 s and then answers what it has: a preview with a cursor, a delete with
  `not_reached` rows the client sends again. That is below the client's 15 s and the peer limit of 30 s. A thread that is already gone and has a
  recovery receipt answers `deleted`, so a repeated request gives the same result without a stored one. An agent's batch works for
  up to 45 s, because sending the rest again would ask the person again.
- **A8 Where.** Pure planning in `goat2-host-ports/src/thread_actions/cleanup.rs`, host part in
  `goat2-host-mcp-dispatch/src/mcp/thread_cleanup.rs`. Host-core only routes the frame in the branch `offload_thread` already uses.
- **A9 MCP `thread.delete_finished`** `{confirm?, threads?, cursor?, clientRequestId}`: the caller's own descendants only, any thread
  kind. Without `confirm` it reads. With it, one human approval names the count and shortened titles and is bound to the exact
  ids and their `seq`. Unsaved work is never deletable here. Outside clients are refused. The caller's fence is held for one
  delete at a time.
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
  (`hold_new_work_now`, the "Force update now" hold) and the server updater gets `--interrupt-running`. The window is read again right
  before the server update starts, and the updater's `--not-after-ms` is at most the window's end. Unknown activity still waits.
  OpenCodex still waits for running threads, because its restart cuts off every thread that runs through it. The control says so.
- **B3 One interruption per version.** Recorded when a server update that may stop work starts. If it did not take, that version waits for
  idle. Other failures keep today's limit of three attempts. Running past the window's end is not one. Runtime installs do not stop threads.
- **B4 Desktop** reads the window and `automaticServerUpdates` from `<dataDir>/settings.json` each minute (`updates/updateWindow.ts`), so it
  works with every window closed. Switch off, no file or an invalid file means no window. Inside it a ready update installs with
  `{automatic, force}` for `restart-when-idle` and `install-on-quit`, never `paused`. It still waits until the person has been away
  for 5 minutes, and never overrides an explicit "when work finishes". Window and switch are read again right before the hand-off.
  One attempt per version and local start date, which also covers midnight and a repeated hour.
- **B4a Both updaters at once.** An unattended forced stop is refused by the host while it installs a runtime, so no installer is cut off. That covers the updater's own installs and those started from the provider list. The
  desktop tries again a minute later.
- **B5 What stops.** The control says that running threads are stopped and not continued by themselves. Workers already report
  `interrupted_by_restart` to their parent, which wakes it. Automatic continuation is left out: it would send
  prompts in a person's name.
- **B6 Bounded quit.** An automatic install, and one a person left to run when work finishes, arms a 60 s limit when it asks the app to quit. Past it the app exits and the helper goes
  on. The helper keeps its 900 s, so an app that is stuck for longer is still reopened. Cancelling the hand-off disarms the limit.
- **B7 UI.** The time is the machine's own, and the control names that machine. One select under the two automatic-update switches: "Wait until idle" or an hour, for example "04:00 to 05:00".

## Budgets
Host-core: about +25 lines (routing, settings, adapter), paid by moving `fleet_states` row logic to `goat2-host-service`. Net 0
or less. `DesktopUpdates.ts`: the scheduler lives in its own file; lines are freed by moving the wait helper out.

## Plan audit
Independent Opus 5.6 (high), 2026-12-24: 0 P0, 8 P1, 11 P2, all accepted. The P1 changed A2, A4, A4a, A5, A7, B2, B4 and B4a. Not done here:
- Finding 10: on macOS and Linux an app attached to a busy background service that it does not own still waits. That service
  updates itself in the window.
- Finding 19: selecting several rows in the sidebar, as GOAT 1 could. Here the choice is made in the dialog, under one parent.

## Code review
Independent Opus 5.6 (high) on `14458a4b0c`, 2026-12-25: 0 P0, 2 P1, 3 P2, 2 P3, all fixed. P1: OpenCodex was restarted inside the
window (B2), and unpushed commits were not named after a branch switch (A4). The regression tests failed before the fixes. While
fixing B2 a second path was found: a run that begins after an idle plan. OpenCodex waits there too.

Round 2 on `e2045c8ad1`: 0 P0, 0 P1, 2 P3, both left open:
- A server update that fails at once late in the window is judged after the window and not counted as a failed attempt, so a broken
  release can be tried again the next night. It stops no thread.
- Commits that only sit on a third local branch are not named. They stay on that branch.

After round 2, #7288 added a check of up to 15 s to provider installs. The admission lock is now taken only when the installer starts.

## Follow-up, 2026-12-25: two tests and one count that #7312 left behind
#7312 (`a0ded6bad1`) left `delete_finished_threads` out of two tables in `crates/goat2-client-core`. On `abccdd52f9` two library
tests failed (781 passed, 2 failed):
- `contract_verify::tests::golden_contract_fixtures_client_frame_and_host_frame_all_parse_and_classify`
- `rpc::tests_remote_gates::exhaustive_client_frame_contract_parity_across_all_344_variants`

The frame is now in `STRICTLY_LOCAL_UI_ONLY_METHODS`, as `phone_policy.rs` refuses it on phones, and in
`CLIENT_FRAME_OPTIONAL_MACHINE_REF`, as it carries an optional `machine`. The phone apps do not send it, so they do not change.

Full CI on `e51e708f62` (run 51692058649) also failed `part5_catalog_examples_describe_validate_and_route_to_real_handlers` in
`crates/goat2-host/tests/mcp_part5_ops.rs`. It still expected 8 entries in `catalog/part5_ops.json`. #7312 added
`thread.delete_finished` as the ninth. The test now expects 9 and checks that the entry is destructive, keyed and not routed to
other machines. It was the only `goat2-host` test that failed in that run.

Independent Opus 5.6 (high), 2026-12-25, both fixes: 0 P0, 0 P1. Left open, P3: the Android fallback tables in `MobileWireFfi.kt` lack
eight entries of the Rust table, seven of them from before this fix. They are used only when the Rust library is unavailable.

## Known failures on macOS, also on unmodified `goat2` (`f7e13ecfc0` or `f11179d7b3`)
- Seven `goat2-host-mcp` `stdio_pool` tests (their fake server needs GNU `sed`).
- `scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree` (at `f7e13ecfc0`).
- `remote_artifact_commands_and_feed_run_on_owner`.
- `force_stop_answers_when_the_engine_never_stops`, sometimes, when the whole crate runs.
- Desktop: one `updaterSecurity` and one `ScreenTabChromium` test.
- Web: `AccountMeshJoinPanel.recovery.test.tsx` in the whole suite (at `3cf5ebd1fd`). It passes alone.

## Tests written first
- Ports: order, cycles, each keep reason, kept ancestors, shared folders, 500-row cap.
- Dispatch with a real store and git: preview deletes nothing; dirty, unpushed and unreadable folders are kept; `includeUnsaved`;
  work that starts after the preview; an injected failure in the middle; ids outside the group refused; delete, cleanup sweep, then restore; a repeated request; MCP authorization and approval binding.
- Fleet and service: outside, inside and across midnight; first attempt only; unknown activity; no setting means today's behaviour.
- Desktop: window on and off, paused, person present, explicit wait, one attempt; quit limit fires, and is disarmed on cancel.
- Web: menu, dialog states, batches, stop, failure list; select saves and clears. Playwright in Light and Dark.
- Contracts: fixtures, round trip, older settings file.
