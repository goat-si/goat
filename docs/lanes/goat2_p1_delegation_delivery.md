# Lane goat2_p1_delegation_delivery

Rows P1-01.2, P1-01.4, P1-01.6, P1-01.7 and P1-01.8 of [docs/prd/catchup/P1.md](../prd/catchup/P1.md) (lines 14, 16, 18,
19, 20): GOAT 1 delegation and result-delivery issues, checked on GOAT 2. Class C4 (keyed MCP, mesh): full review.
Base `origin/goat2` 18f046018. One verdict per row; every fix is red-first.

## Verdicts

| Row | GOAT 1 | Verdict on GOAT 2 | Evidence | Fix |
|---|---|---|---|---|
| P1-01.2 | #3178 | DEFECT (remote child) | Local children: `report_result` checks the caller's live run (`core/mcp_ops.rs` `report_result`, `Caller.run_id` is the runtime's active run, `McpHost::caller`) and the parent gets the report (`actor::after_run`, settle.rs). A task delegated to another machine is a `Worker` there and `report_result` answers "The parent receives it when this run ends", but the origin's completion wake used only the last answer and the run outcome (`deliver_remote_run_completion`), so a blocked or failed report reached the origin as `completed` with other text. Red: `remote_task_report_result_reaches_the_origin_with_its_outcome` (wake had "completed" and "Wrapping up now."). | slice 1 |
| P1-01.4 | #3392 | DEFECT (thread launched on this machine) | Local children: settle.rs wakes parents of children ended or torn by a restart (tests `core_behaviour/restart_durability.rs`). Remote tasks: the watcher resumes from the persisted `completion_seq`. A thread launched here with `notifyOnCompletion` had no persisted position: `restore_watchers` runs after the store settled the run (`core/mod.rs` `start`), so the watcher started past the settled `RunFinished` and the launcher was never told. Red: `local_launch_run_ended_by_a_restart_still_wakes_the_launcher` (timed out). | slice 1 |
| P1-01.6 | #3490 | DEFECT (same path as P1-01.4) | Remote `origin.report` answers ok only after the origin appended the wake (`handle_deliver_origin_report` -> `Msg::Wake` -> `accept_with`), else it returns the error; the remote run-end notice is retried for 24 h and resumes after a restart (`completion_seq`). The run-end notice of a thread launched on this machine was lost across a restart (P1-01.4). | slice 1 |
| P1-01.7 | #3971, PR #4031 | DEFECT (worse than GOAT 1: the failure was never delivered) | A failed worktree preparation ends no run: `worktree::wiring::prepared_events` writes a `workspace_preparation` item under its own run id and `workspace=failed`, no `RunFinished`. The remote watcher (`spawn_remote_completion_watcher`) reports only run ends and questions, so the origin of a task on another machine never heard of the failure; locally `actor::on_prepared` runs no `after_run`, so a parent never got `child.reported` (and `settle.rs` skips children with queued inputs). Stale-over-winner (GOAT 1's `preparationAttempt` ordering) cannot happen on GOAT 2: the origin keeps no per-task terminal record to overwrite, it appends one wake per report (`handle_deliver_origin_report`), and one watcher per thread delivers in log order. Red: `remote_task_preparation_failure_and_retried_success_both_reach_the_origin` (timed out), `local_task_preparation_failure_reaches_the_parent` (timed out). | slice 2 (remote), slice 3 (local, actor.rs hook approved by the coordinator) |
| P1-01.8 | #3751 (12 items) | PARTIAL: 2 items DEFECT (fixed here), the rest N/A or owned by another row; per item below | | slices 3, 4 |

### P1-01.8 items (GOAT 1 #3751)

| Item | GOAT 1 defect | GOAT 2 | Evidence |
|---|---|---|---|
| #3713 | Remote worktree refusal without a reason; Git branch differed from GOAT's record | N/A | A peer's refusal is returned whole (`launch_on_remote_peer`: `if !resp.ok { return resp.into_surface() }`), older peers are refused by capability before sending (`mixed_version_peer_without_lineage_capability_receives_strict_v1_launch_frame`); the card's branch is the one the preparation made (`worktree::wiring::with_created` sets `workspace.branch` from the created checkout, not from the request). |
| #144 | Multi-machine checklist (route clones, remote reviews, probes, rollback) | N/A (feature list, no defect) | Remote reviews exist: `task.create` with `role` and `target.host` (`mcp/remote_dispatch.rs` `task_create`). The rest are feature requests outside this row. |
| #2670 | Decide whether the Bot may launch on linked GOAT servers | N/A (decided: yes) | Only a Worker caller is refused (`goat2-host-ports` `precheck_task_create` / `precheck_thread_launch`: `caller.kind == ThreadKind::Worker`); Bot threads launch on bound Pen 2 peers like any thread; GOAT 2 has no SSH-alias launch path to explain. |
| #3092 | Untracked pending remote launch reservations hold a lane forever | N/A | Remote launches reserve no lane: only local `thread.start` takes a child slot (`Host::reserve_child`, `core/mod.rs`), an in-memory guard dropped after the first input. An uncertain remote send keeps only the `dispatched` correlation (so late reports are accepted), which counts toward no cap. |
| #3095 | Recovered Bot SSH work not openable from Home (no remote environment id) | N/A | No SSH launches; a remote task's result carries `host` and `peerNodeId` (`launch_on_remote_peer`), and the remote card carries `launched_by.environment_id` (`execute_remote_launch`). |
| #3378 | `thread.read` after Stop describes a cancelled notice, `thread.status` the interrupted run | N/A | No notice runs: queued inputs are not runs; read and status both come from the same card (`core/mcp_ops.rs` `thread_read` -> `readable_local_thread`; `remote_dispatch.rs` `thread_status` -> `status_json(card)`). |
| #3407 | Decide whether a provider-native child stays active when its parent settles, archives or is deleted | N/A (decision) | Fixed decision in `docs/lanes/PART1.md` "Follow-ups": Stop stops wait-mode children, async children keep running and report later as inputs. |
| #3498 | A continued review run stuck in Starting with no reason | Owned by P1-02.7 (#3736 turn start stalls) | Admission waits show as `queued` with `providerWait` on the card; a bounded engine-start deadline is a run-start question in `core/actor.rs`, which is P1-02.7's and the run-lifecycle lane's. |
| #3599 | Interrupted MCP writes leave partial results (forks, folders, request ids, no-message launches) | DEFECT (one path), rest N/A | Keyed `thread.start` finishes a half-made child on retry (`mcp_ops.rs` `thread_start`, "A crash may have stopped an earlier attempt"). Found: a child whose first input is refused after `ChildStarted` stayed "running" for its parent forever (`mcp_ops.rs:4531` on 18f046018) - slice 4. No-message worktree launches that never prepare: healed by the run-lifecycle lane (`watch_orphaned_preparation`). |
| #3617 | Public dispatch RPC accepts deferred starts / internal workspace strategy | N/A | No `defer_start`: a workspace strategy on a send is accepted only for a thread with no message yet and is prepared before the run that message starts (`core/commands.rs` "P5-W: a strategy on a send"). |
| #3620 | Lane reservations leak after launches, failures, restarts | N/A | Reservations are in-memory guards released on drop (`ChildReservation`, `core/mod.rs` `reserve_child`); a restart starts with none. |
| #3636 | Parent not updated when a child succeeds after a retried preparation | DEFECT (worse: the failure itself never reached the parent) | Same as P1-01.7 local half - slice 3. |

## Slices

1. Delegated results reach the origin: the remote completion wake carries the worker's `report_result` (outcome and
   summary, as a local child's `child.reported`); a locally launched thread's completion watcher persists
   `completion_seq` and resumes from it after a restart, and does not append a wake the launcher already has.
   Review: round 1 CHANGES (3 P1: legacy bindings, refused wake advanced the cursor, report read from the fold),
   fixed red-first in d01bb74ea; round 2 CHANGES (1 P1: a later delivered wake advanced past a refused one), fixed
   in 3e2940f17 (no third round per AGENTS.md).
2. A remote task's failed preparation reaches the origin: the remote watcher reports each failed attempt once
   (keyed by the attempt's run id) and keeps watching, so a Retry's run end follows it.
   Review: round 1 APPROVE (P2 fix forward: a remote binding saved before `completionSeq` misses a failure recorded
   before the upgrade).
3. A local delegated child's failed preparation reaches its parent: one call in `actor::on_prepared` and one in
   `actor::settle_interrupted_preparation` (coordinator-approved, run-lifecycle lane told) send
   `core/child_preparation.rs`'s notice: the parent is woken (key `child-preparation:<child>:<attempt>`) and any
   `thread.wait` on the child answered; no `child.reported` is written, so the child stays running for the
   parent until its Retry's run reports; restart settlement resends a notice the parent never took.
   Review: round 1 CHANGES (2 P1: restart during the retried run, lost notice), fixed in 4afb86378; round 2
   CHANGES (1 P1: an unrelated waiter could take the notice), fixed in da870c8f8 (no third round).
4. P1-01.8 #3599: `thread.start` refuses a task its log lines cannot hold before making anything (it left a
   half-made child), and a first input refused after the child exists records it as `not_started` for the parent.
   Review: round 1 CHANGES (2 P1: a long key escaped past the 1 KB room, a keyed retry did not register the child
   again), fixed in a9e1f3c3e (the key case red-first); round 2 CHANGES (1 P1: the retry registered before taking
   its child slot), fixed in 6084fcf20 (no third round).
5. Follow-up from the run-lifecycle orphan-watchdog review (coordinator): a keyed `thread.start` replay of a child
   settled `not_started` (the parent's report, or the child's own failed preparation with no input: watchdog, restart)
   answers that result and sends nothing into the dead child (it used to re-register and send its task onto the failed
   workspace); the replay holds its parent's child slot from before it reads what happened until the first input
   landed, so the watchdog (which leaves a child alone while its parent has a start in flight) cannot settle the child
   in between. The watchdog must check and settle under the reservations lock for this to be complete (told to
   goat2_p0_run_lifecycle). Red first: `a_replay_after_the_parent_recorded_not_started_answers_it`,
   `a_replay_of_a_child_settled_failed_without_input_answers_not_started`,
   `a_replay_holds_its_parents_child_slot_while_it_decides` (`core/thread_start_replay_tests.rs`).

## Open follow-ups (P2/P3, fix forward)

- Fixed forward (5): a remote origin binding saved before `completionSeq` existed now resumes just before the
  thread's last run end or failed preparation, like a local launch (slice 2 review P2; red first:
  `a_remote_binding_saved_without_a_completion_position_still_wakes_the_origin`).
- Restart settlement reads whole parent and child logs for each child that waits for Retry (slice 3 review P2).
- Three guards have no red test because the integration harness cannot inject a refused `Msg::Wake` / first
  `Msg::Input`: the held completion position (3e2940f17), the crash window between a failed preparation and its
  parent notice (4afb86378), and the keyed-retry re-registration and slot order (a9e1f3c3e, 6084fcf20).
