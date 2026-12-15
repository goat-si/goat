# 2026-12-15 Board client core projector (C07a)

Lane `goat2_board_c7a_client_core`, base `origin/goat2` `8f1684564f` (board contracts from #6077 merged). Class C3:
a new pure module in `goat2-client-core` and a new UniFFI surface in `goat2-client-ffi`; no host, wire contract or
mobile change.

## Plan

Cycle 07 mobile needs a board view projected in Rust from the host's `goat2_contracts::board` shapes, the way the
thread feed already is (`RowProjector` / `FeedReducer`), so the phone never re-derives board state in JavaScript.

- `crates/goat2-client-core/src/projection/board.rs`: public types and `BoardProjector` (scopes keyed by
  `BoardScopeKey { account_generation, environment_id, machine_id, board_id, epoch }`).
- `crates/goat2-client-core/src/projection/board/scope.rs`: the per-scope rules (events, members, receipts,
  attention, plan, summary, read marker, eviction).
- `crates/goat2-client-core/src/projection/board/patch.rs`: full and incremental `BoardPatch`es, the summary.
- `crates/goat2-client-ffi/src/board_ffi.rs`: `BoardProjectorHandle` and the `FfiBoard*` records; JSON decoded
  with `goat2-contracts` in Rust.
- Out of scope (Cycle 07 mobile PR): Swift/Kotlin module wiring, `generate-bindings.sh`, the WS board frames and the
  Release Hermes simulator run. `projection/reducer.rs` is untouched; `goat2-client-core` gains no dependency
  (`goat2-contracts` stays a dev-dependency, used only to pin `BOARD_MAX_OUTCOMES`).

## Decisions

| Topic | Rule |
|---|---|
| Event order | `BTreeMap` by `seq`; dedup by `seq` and `eventId` (ignored, revision unchanged). |
| Gap | A new event must be `high_water + 1`, else `RevisionGap { expected, got }`. An older sequence the scope lacks (a window hole) is inserted in order. |
| Refusals | `ScopeNotAttached`, `BoardMismatch`, `EpochMismatch`, `RevisionGap`, `StaleMembershipGeneration`, `BeforeJoinedSeq`, `StaleSnapshot`, `ViewerNotMember`. A refusal changes nothing; the caller resyncs with a reset. The last two and `BoardMismatch` go beyond the brief's list: data for another board is a routing bug, an older read must not roll the scope back, and a viewer without its membership has no joined sequence. |
| Snapshots | A paginated read (`more`) applies only through `nextAfterSeq` (the host's `highWater` is kept as the known high water), so the next live event past it is a gap. A resync keeps held receipts and answer markers; the snapshot wrapper may pass cached `receipts`. |
| Membership | Per thread at the highest generation. An older generation update is ignored (`StaleMembership`); a new live event whose author's generation is below the held one is refused. A left membership never turns active again at the same generation. `system` join/leave/tombstone events apply the same way. |
| Joined sequence | From the viewer's membership (`viewerMemberId` in the snapshot); events below it are refused, in a snapshot as in a live update. A person viewer has none. When the viewer rejoins at a later `joinedAtSeq`, held events below it are removed. |
| Receipts | Forward only (`posted < queued < accepted < read < resolved`); a backward or equal receipt is ignored. Kept for held events only. |
| Attention | Unresolved `emergency`, `blocked`, `urgent` (any non-system event with the flag) and `ask`, grouped by `rootEventId`, emergency first. Cleared only by a `resolved` receipt or an `answer` whose `replyTo` names the event; `read` never clears. Unresolved attention events are never evicted. |
| Outcomes | Plan order, capped at 64 (the wire's `BOARD_PLAN_MAX_OUTCOMES`), first id wins; only changed outcomes are re-sent; progress events never touch them. Plan revisions at or below the held one are ignored. |
| Divider | `frozen_new_after_seq` is set once on first attach (to `last_read_seq` when unread events exist). `mark_read_up_to` only moves `last_read_seq` forward and clamps it to the high water. A reset of an attached scope keeps both; remove then reset reopens. |
| Revisions | +1 per change. A new attachment starts above every revision the projector handed out, so a UI revision from an earlier attachment always gets a full patch. |
| Drain | One drainer per scope. `drain(from)` returns rows with a revision above `from` plus removed ids (removals first, then upserts), or a full patch for `from == 0`, `from` below the removal-log floor, or `from` above the revision; `None` when nothing changed. A drain acknowledges `from`, so removal entries at or below it are dropped. A row removed and back again is sent in both lists. |
| Memory | At most 2,048 events (evicts once 2,304 are held, oldest settled first, reported as removed, with their receipts), 8,192 removal entries (older ones raise the floor); resolution markers (answer or resolved receipt) survive eviction and resync, and past 4,608 the oldest markers of events not held are trimmed to 4,096; `remove_scope` frees the scope. |
| FFI | JSON size checked (snapshot 8 MiB, update 1 MiB) and decoded before the lock; the snapshot wrapper `{read, members?, plan?, summary?, receipts?, viewerMemberId?, lastReadSeq?}` denies unknown fields; decode errors name only missing schema fields and positions, never values or unknown keys; a poisoned lock refuses later calls with `Poisoned`. |

## Exported UniFFI surface

`BoardProjectorHandle` (`new`, `reset_snapshot_json`, `apply_update_json`, `drain_patch`, `mark_read`,
`remove_scope`, `revision`, `scope_count`); records `FfiBoardScope`, `FfiBoardPatch`, `FfiBoardSummary`,
`FfiBoardOutcome`, `FfiBoardAttentionItem`, `FfiBoardAttentionEntry`, `FfiBoardEventRow`, `FfiBoardMemberRow`,
`FfiBoardReceiptRow`, `FfiBoardGoal`, `FfiBoardApplyResult`; enums `FfiBoardEventKind`, `FfiBoardAuthor`,
`FfiBoardSystemNote`, `FfiBoardDeliveryState`, `FfiBoardAttentionKind`, `FfiBoardIgnoreReason`,
`FfiBoardMembershipOrigin`, `FfiBoardTrustPartition`; error `FfiBoardRejection`.

## Verification

- `crates/goat2-client-core/tests/board_projection.rs` (13 tests): out-of-order fill and dedup, epoch/board/gap/detached
  refusals leave the scope unchanged, stale generations, joined sequence, forward-only receipts, the frozen divider
  across reads, live events, resync and reopen, attention grouping and clearing, compact drains, outcome cap,
  system events, reattach revisions, and a 2,600-event run with 32 members, a receipt every third event and a drain
  after every event (each drain incremental with exactly the new event; the view rebuilt from patches equals the full
  view after eviction; the unresolved emergency survives; `remove_scope` frees it).
- `crates/goat2-client-ffi/tests/board_ffi.rs` (5 tests): the `goat2-contracts` board fixtures through the handle,
  every update type, malformed/oversized/mismatched JSON refused without change and without echoing values, the
  Swift and Kotlin bindings carrying the board surface. `tests/bindgen.rs` still passes.

## Review round 1 (Codex gpt-6.1-terra, high, on `5dd0ba1677`): FAIL, 5 P1 + 2 P2, all fixed

Each fix has a regression test that failed on `5dd0ba1677`'s logic (7 core tests and one FFI assertion red, then
green after the fix).

| Finding | Fix | Test |
|---|---|---|
| P1 viewer rejoin kept history below the new `joinedAtSeq`; a viewer id missing from the members skipped the bound | held events below the new joined sequence are removed (receipts and attention with them); `ViewerNotMember` refusal | `a_viewer_rejoin_drops_history_before_the_new_joined_sequence`, `a_reset_naming_a_viewer_membership_it_does_not_hold_is_refused` |
| P1 resync from an older read regressed the high water and read marker | `StaleSnapshot` refusal, scope unchanged | `a_resync_from_an_older_read_is_refused` |
| P1 a paginated first page set the cursor to the board's high water | apply only through `nextAfterSeq` when `more` | `a_paginated_first_page_applies_only_through_next_after_seq` |
| P1 an evicted event filled back in before a drain hid its removal, leaving stale receipts in the UI | removals are always sent; UI model test compares patch-built view with the full view | `an_evicted_and_refilled_event_still_reaches_the_ui_as_removed` |
| P1 a resync dropped receipts and resolution | resync carries held receipts and answer markers; snapshot `receipts` | `a_resync_keeps_held_receipts_and_their_resolution` |
| P2 eviction dropped answer markers for unloaded asks | markers survive until a 4,096 surplus | `an_answer_keeps_resolving_its_ask_after_the_answer_is_evicted` |
| P2 unknown field names echoed into `InvalidJson` | only missing schema fields are named | `malformed_oversized_and_mismatched_json_is_refused_before_any_change` |

My own divider test resynced from a read older than an event it had applied; it now resyncs from a current read.

## Review round 2 (same reviewer, on `5bbc15f649`): FAIL, 1 P1 + 1 P2 left, both fixed

Round 1 findings 1-4 and 7 confirmed fixed. Still open:

| Finding | Fix | Test (red on `5bbc15f649`) |
|---|---|---|
| P1 a resolution was kept only through receipts of events in the new window: resolve E, resync from a newer window without E, load E again, E is unresolved | one `settled` map (event id to the sequence that settled it) for answers and resolved receipts, kept across eviction and resync | `a_resolution_survives_a_resync_window_that_leaves_the_event_out` |
| P2 past 4,096 answer markers, every marker of an unloaded event was dropped at once | trim only the oldest markers of events not held, down to 4,096, once 4,608 are held | `answer_markers_beyond_the_bound_drop_oldest_first` |

The owner's review rule allows two rounds; the round 2 fixes are covered by the red-first tests above and the
gates below rather than a third round.
