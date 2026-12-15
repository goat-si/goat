# Thread board core (Wave 1, lane B1)

## Goal

One durable, ordered board per owner thread that the threads working for it can read, post to, wait on and
acknowledge, with loop, deadlock, broadcast, payload and trust guards. This lane ships the foundation: the pure
engine and file store (`crates/goat2-board`), the wire/MCP/WS contracts (`crates/goat2-contracts/src/board.rs`)
and the host port (`crates/goat2-host-ports/src/board/`). Host wiring (actor, MCP router, bot) belongs to later
lanes; nothing is behind a switch because nothing calls it yet.

## Baseline & audit evidence

- Baseline `goat2` `6d9cc461a3` (2026-12-15).
- The master spec artifact was not readable from the lane machine (reported: `artifact.read` not_found); the
  F-numbering below is the lane's own, derived from the lane brief.
- Plan audit: two rounds by an independent reviewer. Round 1 asked for an authoritative transaction model,
  a locking order, a precise torn-tail rule, a fixture for every contract root, safe wire integers and an
  authenticated author. Round 2 asked for renumbered journal positions after compaction, the plan in the
  snapshot, process-local synchronous wait edges, parse-before-truncate, and an idempotency window with no
  count cap. All were folded in before build.

## Decisions

- **Journal is the truth.** `threads/<owner>/board/board.jsonl` holds a header line and then records with `v` and a
  gapless `pos`: board events (membership changes and the tombstone are host-written system events), receipts,
  waiter parked/closed and full plan revisions. A mutation is acknowledged only after append + fsync. `state.json`
  (digest-checked snapshot with `appliedPos`/`appliedOffset`) and `plan.json` are derived: open loads the snapshot,
  seeks to its offset and replays the tail; a lagging `plan.json` is rewritten.
- **Fail closed.** A newer record or snapshot format, a complete line that does not parse, a position gap or a
  snapshot digest mismatch opens the board read-only and leaves the files untouched. Only an unparseable final
  fragment without a newline is torn: it is copied to `board.jsonl.torn-<hash>` and cut. A complete final record
  missing its newline gets the newline.
- **Compaction** writes `board.jsonl.next` (positions renumbered, seq/event ids kept), then the snapshot naming it,
  then swaps; open finishes or undoes an interrupted swap. Reads below `retainedFromSeq` get `cursor_expired`.
- **Serialization.** One mutex per board covers validation through commit and waiter wake-up; an exclusive
  lock file per board refuses a second store (`busy`). The wait-for graph is store-wide, process-local (a
  synchronous wait ends with the process; stale ones are closed on open) and locked after the board, never before.
- **Callers.** `AuthenticatedPrincipal` (person, thread + partition, system) comes from the host. Inputs carry no
  author, provenance, hop or seq (`deny_unknown_fields`). External-partition posts are `untrusted_data`; no board
  event except the person's own grants skill, approval or screen authority.
- **Wake policy.** `BoardEffectiveWakePolicy` (board only / escalation only / always) lives in the journal header.
  `ParentWakePolicy` and `goat.jsonl` v1 lines are unchanged (test `parent_wake_policy_wire_is_unchanged`).
- **Idempotency.** Key (board, caller, clientRequestId) + sha256 of the canonical payload; 24 h window, kept
  across compaction (a replay of a compacted event answers `event_compacted`).

- **Recoverable side effects.** A post returns its deliveries (recipients, plus the owner when the wake policy
  wakes it), the parked waiters it satisfies and whether the owner wakes. Waiters stay parked and deliveries stay
  queued until the host confirms them (`close_waiter`, `mark_accepted`); `pending_wakes` and `pending_deliveries` list
  what is still owed after a restart. `StoreBoardService` hands every committed post and tombstone to the host's
  `BoardEffects`. A member has one parked waiter at a time; a new wait replaces it.
- **Commit vs snapshot.** A periodic snapshot failure after a committed record is retried later and never reported
  as a failed mutation. Compaction's commit point is the snapshot naming the new journal: a failure before it
  changes nothing; after it the board goes read-only until reopened, and the reopen finishes the swap. When the
  snapshot is unreadable next to a pending swap, both journals stay and the board opens read-only without repair.

## Review

- Pre-PR review round 1 (independent, high effort) on `6621c1f67e`: 5 P1 + 1 P2. Fixed: compaction metadata kept
  local until its commit point; no `.next` deletion or journal repair when the snapshot cannot decide; wakes and
  deliveries durable and listed until confirmed; host effects sink; periodic snapshot failure non-fatal; summary
  checks the caller. Regression tests: `f09_compaction_that_fails_at_its_commit_point_leaves_the_board_unchanged`,
  `f16_unreadable_snapshot_beside_a_pending_swap_keeps_both_journals_read_only`,
  `periodic_snapshot_failure_never_fails_a_committed_post`, `wakes_stay_pending_across_a_restart_until_the_host_confirms_them`,
  `an_escalation_is_a_durable_delivery_to_the_owner`, `committed_posts_and_tombstones_reach_the_host_effects`.

- Pre-PR review round 2 (final) on `ead54a4e2f`: 4 P1. Fixed without a third round (two-round cap): after a
  compaction snapshot error the store reads `state.json` back and commits, rolls back or goes read-only from what is
  on disk; compaction never drops events that queued deliveries or open waiters still need; a tombstone leaves
  waiters parked and listed by `pending_wakes` as owed cancellations until the host closes them; a satisfied
  synchronous wait keeps its wait-for edge until `close_waiter`. Regression tests:
  `f09_compaction_keeps_events_that_unconfirmed_work_still_needs`,
  `f27_tombstone_cancellations_stay_owed_until_the_host_closes_them`,
  `f08_a_satisfied_synchronous_wait_blocks_crossed_waits_until_confirmed`.
- NOT RUN: a fault-injection test for a directory-sync failure after the snapshot rename inside compaction
  (no injection point without a test-only file-system seam); the read-back path is covered by reading only.

## F-matrix (tests)

| F | Test |
|---|---|
| F01 | `store_basics::f01_board_is_anchored_to_owner_and_sequence_is_gapless_across_reopen`, `board_contract::f01_board_id_is_anchored_to_the_owner_thread` |
| F02 | `validate_tests::f02_text_boundaries`, `store_basics::f02_oversize_post_changes_nothing` |
| F03 | `validate_tests::f03_attachment_admission` |
| F04 | `store_basics::f04_idempotent_replay_survives_reopen_and_conflicts_on_new_payload`, `f04_replay_after_compaction_reports_the_compacted_event`, `store_concurrency::concurrent_retries_of_one_request_make_one_event` |
| F05 | `store_recovery::f05_*` (fragment, unterminated v1/v2, mid-file), `store_crash::f05_*` |
| F06 | `store_basics::f06_event_posted_between_read_and_wait_is_returned_not_parked`, `store_concurrency::f06_reader_looping_read_then_wait_never_misses_concurrent_posts` |
| F07 | `validate_tests::f07_hops_rings_cooldown_rate`, `f07_owner_dialog_two_member_ring_and_snapshot` |
| F08 | `validate_tests::f08_graph_cycles_and_removal` |
| F09 | `store_basics::f09_old_cursor_after_compaction_is_expired_with_resync_point`, `store_crash::f09_interrupted_compaction_rolls_forward_or_back` |
| F10 | `store_basics::f10_foreign_epoch_is_refused_with_current_epoch` |
| F11 | `validate_tests::f11_broadcast_limits`, broadcast part of `store_scale` |
| F12 | `store_basics::f12_explicit_joiner_sees_nothing_before_it_joined_even_after_reopen` |
| F13 | `validate_tests::f13_plan_compare_and_swap`, `store_basics::f13_*`, `store_concurrency::concurrent_plan_updates_have_one_winner` |
| F14 | `validate_tests::f14_trust_and_authority`, `store_basics::non_members_and_external_threads_are_kept_apart` |
| F15 | `validate_tests::f15_delivery_order`, `store_basics::f15_receipts_move_forward_only_and_read_is_not_resolved` |
| F16 | `store_crash::f16_*` (1,134 thread folders -> 0 board folders, lagging snapshot, tampered/future snapshot, lagging plan file), `store_recovery::f16_*` |
| F27 | `store_basics::f27_tombstone_blocks_writes_cancels_waiters_and_late_acks_do_not_revive` |
| F28 | `store_scale::f28_hot_paths_stay_bounded_at_scale` (1,134 left + 6 active, then 32 active, 10,000 events: a post scans 0 events and visits 0 members; initial read scans <= 200; broadcast visits <= 32; reopen decodes only the tail) |

## Open

- Host wiring (MCP `board.*` tools through `BoardService` + `dispatch_tool`, WS actions, delivery into mailboxes,
  waking parked waiters and the owner) is the next lanes' work.
- The rate-limit penalty is guard state in the snapshot, not a journal record: a crash before the next snapshot
  can forget a penalty (it re-trips after 20 posts).
- `store_scale` spends most of its time in fsync (about 60 s on a Mac, CPU 13%).
