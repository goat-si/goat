# Board C03-Actor: board-only result routing, automatic board wakes, durable push wake

## Goal
Wave 2 lane C03-Actor (P0-01, P0-02, P0-06) on top of the W0 wiring (`Host::board()`, PR #6088):
a routine result of a child or launched thread goes to its parent's board instead of waking the parent
when that board says `board_only`; committed board events wake their recipients and parked
`board.wait` callers with a dedicated automatic actor message that never releases a person's Stop
or usage-limit hold; only typed urgency steers a running turn; owed wakes survive a crash.

## Baseline & Audit Evidence
- Baseline: `origin/goat2_board_w2_wiring` at `c39c5a1fe4`.
- Observed at the baseline: `actor/finish.rs` `child_result_inner` fell through to a normal wake
  input when a live waiter vanished, without checking the link policy; `settle.rs`
  `rewake_lost_wait_results` rewoke every result recorded inside an open parent run
  (`run_open`) regardless of policy; the launch watcher (`completion.rs`
  `deliver_local_run_completion`) and the origin-side `handle_deliver_origin_report` always woke
  the launcher for a completed run end.
- Observed: the board engine stored the wake policy only in the journal header, with no getter or
  setter; no host listener was registered on `host.board().effects()`; shutdown did not flush.
- `QueuedInput` carries no request id, so a queued wake's provenance after a restart has to be told
  from fields the queue keeps (source, author, sender, creation source, text).

## Decisions
- `ParentWakePolicy` (wire) is untouched. The effective policy is the parent's board's
  `BoardEffectiveWakePolicy`: a result goes to the board only when the parent has a board, it is
  writable, the child (or launched thread) is an active member, the policy that applies to that thread
  is `board_only`, and the status is routine (`routes_child_result`: anything
  `EscalationOnly` would not wake for). A failure or an outcome the host could not tell still wakes.
  Threads without a board are unchanged, and no lookup creates a board.
- `goat2-board`: journal record `WakePolicy { policy, threadKey? }` (board policy, or a per-thread
  pin kept in the snapshot), `FileBoardStore::{wake_policy, set_wake_policy, pin_wake,
  child_result_route, board_owners, owed_wakes, all_owed_wakes, confirm_wake}`, `ChildResult`,
  `BoardWake`, `PostOutcome::wakes` and `wake::fast_path`. The routed post is authored by the
  child's membership, names no recipient (so it queues no delivery and wakes nobody) and uses the
  result's wake key `child:<thread>:<run|restart>` as its request id, so recovery re-posts are
  answered from the board's idempotency record.
- Explicit legacy override: `thread.launch` with `notifyOnCompletion: true` or
  `reportDelivery: wake` pins that thread to `always` in `threads/<launcher>/board-pins` (fsynced,
  beside the board folder, so it holds before a board exists and creates none), written before the
  launch binding is persisted; a pin that cannot be written refuses the launch (retryable).
  `thread.report_result` and `origin.report` are unchanged.
- Paths: worker completion and the dropped-waiter fallthrough (`finish.rs`), local launch completion
  (settles the awaited launch and advances the cursor only after the post is durable; a failed post
  falls back to the legacy wake), and restart recovery (`settle.rs`, also when `run_open`). Recovery
  spares the wake only when the board durably holds the result: it checks the idempotency record and
  the journal and posts it when missing (a failed post wakes), so it never posts twice.
- A remote launch's run end (origin side, `deliver_report.rs`) keeps the legacy wake: the explicit
  flag cannot ride the peer dispatch ledger from this lane's files, and remote board membership is
  the mesh lane's.
- `Msg::BoardWake(NewInput, urgent, reply)` (`actor/board_wake.rs`): source `system`, no author or
  sender, creation source `server`, text prefix `[board wake] `, admitted with `automatic = true`
  and once per request id (the duplicate check is the one `Msg::Wake` used, moved to
  `Actor::prior_wake`). It steers only when `urgent`, not held, no open usage limit, no open request
  and the engine steers now; otherwise it is a follow-up (an idle thread starts on it unless a hold
  keeps it queued). `thread_rules::is_board_wake` recognises the queued shape, so `is_automatic`
  classifies it after a restart.
- Fast path (`wake::fast_path`): an `emergency`, or typed `urgent` on `blocked` or `ask`. Urgency is
  never read from text. `DeliveryIntent.urgent` carries it; the event index keeps raw `urgent` and adds
  `fastPath` (absent in an older snapshot: false, so old data never gains a steer).
- Listener: registered once as recovery ends (`settle::resume_queued_runs`); it hands each
  delivery and asynchronous parked waiter to its thread and confirms (`mark_accepted` /
  `close_waiter`) only after the actor answered; a tombstone hands over the cancelled waiters.
  At start every owed wake of every existing board is handed over again. Synchronous waits
  (`untilAnswerTo`) are left to their own call. Shutdown calls `host.board().flush()`.

## Ratchets
host-core production lines +157 against origin/goat2 (budget 165; ratchet 91340 / 91495 after the
merge of origin/goat2); `Inner` fields 50/50 and
locks 19/20 (+0); host-core internal deps 34/34 (+0); resident prompt +0. Largest touched files:
`accept.rs` 989 (untouched), `finish.rs` 973, `handle.rs` 933, `board_wake.rs` 144.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_board_w2_c03_actor` | C03-Actor lane | board engine wake API, actor wake, routing, tests | see PR (2026-12-15) |

## Verification Proofs
On the branch at the final head (after merging origin/goat2 at `7e05526571`), with
`RUST_TEST_THREADS=4`:
- `scripts/disk-preflight.sh` -> ok (276 GB free).
- `cargo test -p goat2-board` -> 53 passed, 0 failed (incl.
  `an_event_index_from_an_older_snapshot_never_gains_the_fast_path`).
- `cargo test -p goat2-host-ports --lib` -> 362 passed, 0 failed.
- `cargo test -p goat2-host --test board_actor_wake` -> 12 passed, 0 failed.
- `cargo test -p goat2-host --test core_behaviour` -> 359 passed, 0 failed.
- `cargo test -p goat2-host --test orch_v2_queue_and_receipts` -> 11 passed, 0 failed.
- `cargo test -p goat2-host-core --lib` -> 623 passed, 0 failed, 1 ignored (existing).
- `cargo clippy -p goat2-board -p goat2-host-ports -p goat2-host-core -p goat2-host --all-targets -- -D warnings`,
  `cargo fmt --check`, `pnpm check:ratchets`, `check-layers.py` (67 crates, 0 violations) and
  `check-discipline.ts origin/goat2 HEAD` (0 findings) -> exit 0.
- Fail-before (each fix disabled by a temporary edit, then restored): routing off -> 3 tests FAILED
  (child, launch, restart); recovery bypass for BTrun_openBT -> restart test FAILED; no queued
  provenance -> held-restart test FAILED; urgency from any typed flag -> urgency test FAILED; wake
  disguised as an agent message -> held-restart FAILED, and admitted non-automatic as well -> live
  Stop-hold test FAILED too; pin only on an existing board -> launch test FAILED; recovery that only
  checks routing -> recovery-post test FAILED; ignored pin failure -> pin refusal test FAILED.
- Review: gpt-6.1-terra high, round 1 on `271ef2873f`: FAIL (P1 old snapshot urgency, P1 pin lost,
  P2 24 h duplicate), fixed in `6213e45f60`. Round 2 on `6213e45f60`: FAIL (P1 recovery inferred a
  post from current eligibility, P1 ignored pin failure, P2 run id mismatch), the P1s fixed in
  `e0335f9c00` with fail-before tests; no third round (two-round limit), left to the PR checks.
- NOT RUN: a Windows build; a deterministic test of the dropped-live-waiter race.

## Open Gaps
1. Children and launched threads are routed only when they are board members; adding them at spawn
   is the membership lane's (C02) work. The tests add members through the store.
2. A pinned thread stays pinned for that launcher (no unpin yet).
3. No host producer posts the host-verified urgent events yet (needs_human, fatal failure, watchdog,
   disk under 40 GB); any producer that posts a typed `emergency` or urgent `blocked`/`ask` gets the
   fast path.
4. A member whose thread lives on another host cannot be handed a wake here: it stays owed (mesh lane).
5. The dropped-live-waiter race in `finish.rs` has no deterministic test (the window is between the
   append and the waiter leaving); the code path shares the policy check proven by the other tests.
6. A child that finished without a report and whose result was posted just before a crash is
   recovered with run id `restart`, not its run, so the board gets a second event for it (review P2,
   fix forward: recovery would need the child's last run id).
7. Remote launches always take the legacy wake (see Decisions).
