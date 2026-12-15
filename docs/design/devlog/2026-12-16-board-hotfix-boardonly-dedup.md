# Board hotfix: new boards are board_only, one board wake per thread

## Goal
Fix two board wake bugs found while dogfooding `20261215.2`: a board created on first use
woke its owner like a legacy parent (`always`), so routine posts to the owner and routine child
results still woke it, and one post that both queued a delivery and satisfied a parked
`board.wait` queued two `[board wake]` inputs for the same thread.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `7127eab00a`.
- Observed: the three production `create_board` callers passed `Always`
  (`board/access.rs` through `from_parent(default)`, `ws/board.rs` `join_thread`,
  `board/runtime.rs` `enrol_remote_child`). `git log -S` shows `BoardOnly` and
  `set_wake_policy` only in tests, so no shipped build wrote a `board_only` journal.
- Observed: `handle.rs` made every `to` member (and every broadcast member) a queued receipt, so
  a routine `to: [owner]` post woke even a `board_only` owner; the wake policy only decided
  whether an unaddressed owner was added.
- Observed: `PostOutcome::wakes` and `owed_wakes` chained deliveries and satisfied waiters; the
  remote push path (`auto_hub/board_wake.rs`) offered one push wake per waiter and per delivery,
  and the receiver turns each into its own input.

## Decisions
- `BoardEffectiveWakePolicy::for_new_board`: `board_only`, or `escalation_only` when the creating
  child's parent link to the owner is `escalation_only`. All three creators use it. Existing boards
  keep the policy stored with them; threads without a board are unchanged; `board-pins`
  (`notifyOnCompletion: true` / `reportDelivery: wake`) still wake.
- On a `board_only` board the owner's receipt for a post that names it (or a broadcast) is written
  as `posted` (the contract's "written to the board" state) unless the post is on the fast path
  (`emergency`, or typed `urgent` on `blocked` / `ask`). A posted receipt is not owed (only
  queued receipts are handed over or hold back compaction) and still moves to read / resolved on an
  ack. `deliveries_for` returns queued receipts only; a tombstone counts queued deliveries.
- `wake::merge_wakes`: per board, thread and event, a waiter folds into the first wake for the same
  event (a delivery when there is one; waiters sorted by id, as a restart lists them). Each
  `BoardWake` names its event: a delivery's event, the post's event for a waiter a post woke, and at
  a restart the first event that satisfies the waiter (`pending_wake_events`); a cancelled wait has
  none and never folds. A waiter satisfied by another event keeps its own wake, so confirming an older
  delivery whose input predates that event can never close the waiter unwoken. Deliveries never fold
  into each other (each carries its own event and a bot's hand-off). `confirm_wake` confirms the
  folded ones first and the wake's own confirm last, stopping at the first error, so whatever a crash
  or an error leaves owed carries the request id the thread already logged and the actor's
  request-id check drops it.
- A parked wait is woken once: the board handle remembers (in memory) the asynchronous waiters a
  post already returned, and a later matching post before the wake is confirmed does not return them
  again. A restart lists the waiter for its first matching event, the same one.
- Bot conversations: a refused bot hand-off whose wake also answers a parked wait opens a root (as
  the waiter's own wake did) instead of dropping, so the waiter is never closed unwoken.
- Remote push wakes: one push wake per merged wake. A folded waiter stays wanted (an entry an earlier
  pass queued is not withdrawn) and is offered on its own once the merged wake's own push wake is
  dead-lettered; a successful send closes the folded waiters of the matching merged wake before its
  own cause. Wire format unchanged.
- Not changed: a local child joins its owner's board only when it uses a board tool (or through the
  remote enrolment); a child that never touches the board still wakes its parent as before.
- Merge with #6127 (`a3a67f2abb`): answer-specific waits now get board wakes too, so the merge and
  the woken-once rule cover every parked wait and the remote path uses `owed_wakes` (the separate
  remote list is gone). `waiter_match` returns the first matching event within the wait's deadline
  and feeds both `pending_wake_events` and `deadline_wakes`. A deadline wake for a timely match is
  the same merged wake (same request id) a post or a restart hands over; a timeout wake names no
  event and never merges; `confirm_one` closes a timeout as `expired`.

## Ratchets
host-core production lines +0 (`crates/goat2-host-core` untouched).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_board_hotfix_boardonly_dedup` | board hotfix lane | new-board policy, owner receipts, wake merge | see PR (2026-12-16) |

## Verification Proofs
On the branch working tree (final code, before commit), base `origin/goat2` `7127eab00a`:
- `scripts/disk-preflight.sh` -> ok (452 GB free, dev-machine-check ok).
- `cargo test -p goat2-board` -> ok (lib 12, store_basics 19, store_concurrency 4, store_crash 11,
  store_recovery 7, store_scale 1, store_wakes 6).
- `cargo test -p goat2-host-ports --lib board::` -> 12 passed.
- `cargo test -p goat2-host-ws --lib` -> 500 passed, 1 ignored.
- `cargo test -p goat2-host-mcp-dispatch --lib` -> 593 passed, 2 failed, 1 ignored. The two failures
  (`screen::headless_browser_host_tests::headless_host_screen_run_routes_tabs_through_the_headless_browser`,
  `...::disabled_browser_skill_refuses_tab_calls_and_leaves_other_surfaces_alone`) are the headless
  browser refusing `open_tab` (`unavailable`) on this Linux machine; they fail identically with the
  production changes stashed (base code).
- `cargo test -p goat2-host-bot --lib` -> 295 passed.
- `cargo test -p goat2-host --test board_mcp --test board_actor_wake --test board_bot_collab --test board_ws
  --test board_mesh_hub --test board_cycle08` -> board_actor_wake 14, board_bot_collab 11, board_cycle08 4
  (4 ignored), board_mcp 5, board_mesh_hub 10, board_ws 5, all passed.
- `cargo clippy -p goat2-board -p goat2-host-ports -p goat2-host-mcp-dispatch -p goat2-host-ws -p goat2-host
  -p goat2-host-bot --all-targets -- -D warnings` -> ok. `cargo fmt --all --check` -> ok.
- `node scripts/check-ratchets.ts` -> pass (host-core-src-lines 91425 / 91495, untouched).
  `python3 scripts/check-layers.py --manifests` -> ok, 67 crates, 0 violations.
- Red first (each new test run against the original production code, or with only the relevant line
  disabled): store_wakes `a_post_that_delivers_and_satisfies_a_wait_wakes_the_thread_once`,
  `owed_wakes_after_a_crash_merge_to_the_same_single_wake`,
  `a_board_only_owner_reads_a_routine_post_to_it_from_the_board`,
  `a_waiter_satisfied_by_a_later_post_keeps_its_own_wake_after_a_restart`,
  `a_second_post_before_the_wake_is_confirmed_never_wakes_the_wait_again`; board_actor_wake
  `a_board_created_over_mcp_is_board_only_so_a_routine_child_result_stays_on_it` (policy was Always),
  `a_post_to_a_waiting_owner_wakes_it_once` (2 board wakes); host-bot
  `one_post_that_mentions_a_waiting_remote_member_is_one_push_wake` (2 push wakes). All failed red, pass green.
- Review: plan audit 2 rounds and code review 2 rounds (Codex `gpt-6.1-terra`, high). Every P1 raised was
  fixed or rebutted with evidence (legacy BoardOnly journals: `git log -S` shows BoardOnly and
  `set_wake_policy` only in tests). The last round's P1 (a later post re-waking a wait woken by an
  earlier unconfirmed post) was fixed after the second code round and was not reviewed again (round cap).
- NOT RUN: CI opt-in jobs (`ci:rust-test`, `ci:rust-full`) on the PR head; the post-merge run on macOS.
- After merging `origin/goat2` at `a3a67f2abb` (#6127): `cargo test -p goat2-board` ok (store_basics 23,
  store_wakes 7, including `a_wait_merged_into_a_delivery_keeps_that_wake_at_its_deadline`, red with the
  deadline merge removed); host-ports `board::` 12; host-ws 500 (1 ignored); host-bot 305; goat2-host board
  tests (board_actor_wake 17, board_bot_collab 11, board_cycle08 4 + 4 ignored, board_mcp 9,
  board_mesh_hub 11, board_ws 6); clippy `-D warnings`, fmt, ratchets (host-core 91482 / 91495, this
  branch +0), check-layers and check-discipline ok; host-mcp-dispatch `--lib` 593 passed with the same two
  headless-browser failures as on base.
