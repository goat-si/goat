# P12-9a: Rust RowBatch projector in `goat2-client-core`

Lane: PRD Part 12, Wave E, P12-9a (PABCD). Base: `origin/goat2` @ `eb5dc02e0db2` (P12-11 `goat-thread-feed` #5481 and
P12-14 `goat2-client-markdown` #5482 merged). Branch: `feat/p12-9a-rust-row-projector`. Class: C2 (new pure-logic module in
a layer-0 crate; no wire, store, permission or app change). Owned paths: `crates/goat2-client-core/src/projection/**`,
`crates/goat2-client-core/src/lib.rs` (re-exports), `crates/goat2-client-core/Cargo.toml` (path dep on
`goat2-client-markdown`), `crates/goat2-client-core/tests/projection_*.rs` plus their support and fixtures, this devlog.
Plus the core follow-up P12-8 asked for: `TextSnapshot.base_utf16` in `src/stream.rs`. Not touched: `goat2-client-ffi`,
`goat2-client-cache`, `apps/mobile/**`.

## Plan

### What the contract really is
`apps/mobile/modules/goat-thread-feed/src/contract.ts` and `reducer.ts` (the reference reducer Swift and Kotlin match):
15 kinds; lanes `text` (user, assistant, reasoning, status) and `output` (tool) as `{ base, value }`; ops `insert {afterId|null,
rows}`, `appendText {id, lane, offset, text, base}`, `replaceText {id, lane, base, text}`, `updateItem {row}` (absent lanes
keep their text), `remove {ids}`, `resetWindow {rows}`; `RowBatch {fromRevision, revision > fromRevision, ops, hasMore}`.
There is no `updateTail` op: the brief's "streaming tokens emit only updateTail" is `appendText` / `replaceText` on the reply
row's `text` lane and nothing else.

### Module `crates/goat2-client-core/src/projection/`
- `row.rs`: `FeedRowKind` (15, wire names, lanes per kind), `RowBody` (one variant per kind with the contract's required and
  optional fields), `FeedRow {id, body, text, output}`, `TextLane`, `RowOp`, `RowBatch`, enums for work status, tone, plan
  item state, media kind and approval decision. `FeedRow::validate` ports `validateRow` (incl. `isHttpUrl`, positive
  heights, unique non-empty decisions, one label per decision, lanes only where the kind has them), so the projector refuses
  an entry the native side would reject instead of sending a batch that fails.
- `json.rs`: `RowBatch::to_json` / `FeedRow::to_json`, a dependency-free writer in the contract's field names
  (camelCase), so the native view's existing `applyRowBatch(json)` takes the output unchanged.
- `projector.rs`: `RowProjector`, one per `StreamScope` (`Thread` and `GoatBot` share all code). Inputs:
  1. `set_entries(entries, &CardIndexes)`: the ordered structural list from the caller. `FeedEntry::Row {key, body, text,
     output}`, `FeedEntry::ChildCards {parent_thread_id, steer_label}` (expands to `subagent` rows from
     `CardIndexes::child_cards`) and `FeedEntry::FollowedThreads {bot_id, fallback_title}` (expands to `botActivity` rows from
     `followed_threads`). A keyed diff against the held order emits `remove` for rows gone or moved (moves chosen by a longest
     increasing subsequence, so kept rows stay put), grouped `insert`s with `afterId`, and `updateItem` only for rows whose
     fields changed. An unchanged list emits nothing.
  2. `apply_change_batch(&ChangeBatch)`: core changes of this scope. `TextAppended` -> `appendText` with the core's
     offset/base arithmetic; `TextReplaced` -> `replaceText`; `ToolOutputFinished` -> `updateItem` with `finished: true`;
     `ItemCleared` settles the lane (the row keeps showing the last text until the next structural entry supplies the
     committed text, so completion does not flash); `SourceReset` / `ScopeRemoved` drop live lanes (rows fall back to their
     committed text, projector-made rows are removed); `ResyncNeeded` emits nothing. Appends already held (a replay after
     `seed_streams`) are skipped or trimmed to the units past the held end, the P12-8 snapshot rule. A revision gap is an
     error, so the caller re-seeds.
  3. `apply_index_notifications(&CardIndexes, &IndexNotifications)`: re-reads only the told child lists and bots that
     have a section here; per row, `HeldCard::rev` equality skips the row, and the row is updated only when its projected
     fields changed (a running child's excerpt is not shown, matching `childCardViewEqual`: excerpt-only ticks emit 0 ops).
  4. `seed_streams(&ClientCore)`: resume live lanes from the core snapshot (`texts()` with the new `base_utf16`, and
     `tool_outputs()`), for a feed opened while a reply streams.
- Row ids, deterministic and collision-free (`:` and `%` escaped in each part): `item:<source>:<item>` for item rows (so a
  reply that streams before its structural row is that same row), `row:<key>` for named rows, `child:<list>:<node>:<thread>`
  (a re-parented card gets a new id, so a move never collides within one batch), `follow:<bot>:<env>:<thread>:<task>`.
- Item rows not yet in the structural list (P12-3 hold): an assistant or reasoning stream becomes a projector-made row at the
  end of the window once its text is non-blank (`js_trim`), and leaves if it goes blank again; tool output for an unlisted
  item is held and shown when its row arrives. Plan and widget streams have no lane in the contract and are not shown.
- Queue and batches: ops queue in order; consecutive text ops of one row lane fold (append+append, replace+append,
  any+replace) until an op names that row; `drain(byte_budget)` returns the ops that fit, splitting a large `insert` or
  `resetWindow` by rows (`resetWindow(head)` + `insert(after head)`), with `revision = fromRevision + 1` and `hasMore`.
  `reset_window()` (after a native rejection) drops the queue and queues one `resetWindow` with every row.
- `markdown.rs`: optional (`ProjectorOptions { markdown: true }`) per-row `goat2_client_markdown::MarkdownStream` for assistant
  and reasoning rows, fed by the same lane ops (append for a pure append from base 0, `set_text` otherwise, `finish` on
  settle), read through `RowProjector::markdown(row_id)`. The RowBatch contract carries plain lanes, so this never changes
  the batches.
- `TextSnapshot.base_utf16` (additive): the UTF-16 units dropped before the held live text. P12-8's `#[uniffi::remote]`
  mirror of `TextSnapshot` must add the same field when both land.

### Verification plan
- RED first: `tests/projection_*.rs` against the missing module; `base_utf16` test against the missing field.
- `tests/support/feed_reducer.rs`: a Rust port of `applyRowBatch` / `validateRow` / `summarizeRows`, proven against the
  feed's shared fixture `apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json` (every case, rows, diff and
  rejection). Every projector test applies every drained batch (as JSON) through it and checks it is accepted and that the
  rebuilt rows equal `RowProjector::rows()`.
- Golden: `tests/fixtures/projection-row-batches.json` holds the exact batch JSON of small Thread and GoatBot scenarios
  (all 15 kinds, every op), regenerated only with `GOAT2_UPDATE_GOLDEN=1`.
- Stress: a Rust port of `apps/mobile/src/perf/stressWorkload.ts` (mulberry32, same seed) that must reproduce its pinned
  fingerprint `004178b7`; replayed in 8 ms frames through `ClientCore` + `CardIndexes` + projector for both scopes:
  the 28,000-line transcript, the 100-chunk reply (only text ops on the reply row, 0 structural ops while it streams), 15
  tools, 47 children (one insert for the burst, 0 ops for running children's excerpt ticks), bot follow updates.
- Gates: `cargo fmt --all --check`, `cargo test -p goat2-client-core`, `cargo clippy -p goat2-client-core --all-targets
  --no-deps -- -D warnings`, `python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`.

### Out of scope
FFI exposure (P12-8 #5476), wiring into `apps/mobile` (P12-12 thread / P12-13 bot), the cache (P12-10). The structural list is
built by the caller (today `buildThreadFeed` / `buildGoatBotTimeline` in TS); porting those builders is not this slice.

## A gate: FAIL (Terra) and "not ready" (Opus advisor); the plan was revised as follows

Codex `gpt-6.1-terra` xhigh (review task) returned FAIL with five P1s. The `aside exec` Opus 5.5 advisor (reading the files on
disk) returned "not ready" with two P0s. Each finding was checked against the source; all were accepted except where noted.
Where this section and the Plan above differ, this section wins.

- **Seeding** (Terra P1, advisor P1): trimming replayed appends after a snapshot cannot undo older replaces, clears and
  resets still queued. `seed_streams` refuses unless the core queue is drained (`pending_changes() == 0`) and records
  `core.revision()` as the cut, so nothing older replays. The append-trimming replay rule is dropped.
- **Item identity / input model** (Terra P1, advisor P0): fixed `item:<source>:<item>` ids lose `run_id` and cannot express the
  bot's `run-reply:<run>:<n>` keys, activity groups or inline children. Now the caller owns row keys (`row:<key>`), and a row
  opts into live text with an explicit `LiveBinding { source_thread, item_id, run_id? }` (a `None` run on either side
  matches, the newest matching stream shows). Projector-made rows are opt-in (`show_unlisted_replies`, assistant text only,
  ids `live:<source>:<run>:<item>`); reasoning, worker and bot streams nobody binds never show. `hide_while_blank` gives the
  P12-3 "first non-blank text" rule to caller rows. Children can also be placed one by one (`FeedEntry::ChildCard`), and a
  section leaves out cards placed elsewhere.
- **Recovery after a refusal** (Terra P1, advisor P1): `reset_window(native_revision)` drops the queue and every batch drained
  after the refused one and sends `resetWindow` from the revision the refusal reported; a late refusal of an in-flight batch
  does the same again and converges.
- **Kinds and lanes** (Terra P1, advisor P0): a kind change is `remove` + `insert` with lanes; `updateItem` never carries a
  lane; every lane change is `appendText` / `replaceText`. The append fast path requires the shown lane to mirror exactly
  that stream (a per-lane `seq` record), otherwise the row gets a full look.
- **Queue consistency** (Terra P1): ops are built against, and immediately applied to, the projector's model of the native
  rows; text ops fold only while no later op names the row (including an `insert` anchored on it). A move's `remove` and the
  rest of its pass always ship in one batch; large `insert` / `resetWindow` split tail-first (advisor: a pinned chat must
  not jump).
- **Completion and resets** (advisor P1): "whichever changed last wins": a live stream shows while it streams; once settled,
  the committed text shows only if it changed after the last streamed text. So the completion and the final text can arrive
  in either order without a flash, and a caller that never updates keeps the streamed text. `SourceReset` settles the
  source's streams (keeps what is shown); `ScopeRemoved` makes the projector inert; `finished` is latched per stream.
- **Statuses** (advisor P1): card and follow statuses map totally (unknown follow status: running).
- **Followed-thread titles** (advisor P1): follow rows carry no title; the section takes a caller `titles` map plus a fallback,
  so a card change never needs to reach a follow row.
- **Core batches** (Terra P2): gap tracking accepts equal watermarks and empty batches; every batch goes to every projector.
- **Layering** (Terra P2, advisor P2): `goat2-client-markdown` is in `same_layer_deps`. Markdown stays, off by default.
- **FFI** (Terra P2): `TextSnapshot.base_utf16` is a new required field: P12-8's `#[uniffi::remote]` mirror
  (`crates/goat2-client-ffi/src/types.rs` on its branch) must add it in whichever PR lands second. It is not source-compatible
  for that mirror. `base_utf16` is 0 today: the reducer restarts a live text at offset 0 on every replace (advisor P2).
- Not taken: per-op revisions inside a batch (the contract needs `revision > fromRevision`, so a batch counter is used).

## Build (B)

- `src/projection/`: `row.rs` (15 kinds, bodies, ops, `validate` port), `json.rs` (dependency-free writer),
  `ids.rs`, `queue.rs` (fold, budget, tail-first split, move groups), `projector.rs`, `mod.rs` (rules). `lib.rs` re-exports;
  `stream.rs` gains `TextSnapshot.base_utf16`.
- `RowProjector::wanted_rows()` works the rows out from scratch; every test pump asserts the incremental rows equal it
  (lanes `None` and `{0, ""}` compare equal, as the contract reads them).
- Tests: `tests/projection_contract.rs` (the Rust port of `reducer.ts` replays the feed's shared fixture step for step; every
  kind serializes to a row the feed accepts), `tests/projection_projector.rs` (19 behaviour tests including 12 random
  500-step interleavings with refusals and random budgets that hit all six ops), `tests/projection_golden.rs` (exact batch
  JSON for a Thread and a GOAT Bot scenario using all 15 kinds, `tests/fixtures/projection-row-batches.json`, which also
  replays itself through the feed), `tests/projection_stress.rs` (the stress workload port and its replay).

### Proofs
- RED: the kind-change test failed on the first build (an unchanged id order hid a kind change: no op at all); fixed in
  `diff_order`. The from-scratch check then failed the random test (empty vs absent lane, a contract equivalence). A
  hand-built batch exposed a resumed settled stream not refreshing its rows' `streaming`; fixed.
- Mutations, each caught by a named test: fast-path mirror guard removed (`an_append_never_lands_on_text_from_another_source`),
  move groups not kept together (`moves_and_kind_changes_carry_their_lanes`), running excerpts shown
  (`a_burst_of_47_children_is_one_insert_and_running_ticks_are_silent`), committed text never winning after settle
  (`final_text_before_completion_waits_for_the_completion`), finished latch removed (`command_output_tail_and_finish`).
- Stress port: reproduces the TS `PINNED_FINGERPRINT` `004178b7` (after one RED: the first port drew two words per count).
  Replay, pinned in `tests/fixtures/projection-stress.json`: 228 frames; thread scope 617 rows, 17 inserts (transcript,
  the 47-child burst as one insert, 15 tools), 114 appends, 16 replaces (one first delta per stream), 30 updates (tool status
  and finish), 0 removes, 0 resets; the reply row is only appended to after its insert; each child row is named once (its
  insert) through 20 running children ticking; bot scope 8 rows, the reply inserted at its first non-blank text then 99
  appends, six follow rows each named once. The two surrogate-pair chunks are fed with the half pair moved to the next
  chunk (a Rust string cannot hold it).

## C gate round 1: FAIL (Terra) and "not ready" (Opus advisor); all fixed

Terra (`continueFrom` the A-gate review, at `f40d5385d4`) found one P1 and four P2s. The advisor (`aside exec`, reviewing
`0ab87f8061`) confirmed every A-gate finding fixed with line references, found no refused batch in its own 1000-seed fuzzer
without refusals, and found two more P1s plus surface items for P12-8. Every finding was checked against the code; all are
fixed except where noted.

| Finding | Fix | Proof |
|---|---|---|
| P1 (Terra): an unlisted reply replaced and cleared in one batch, or cleared then followed by unrelated entries, lost its text; a row adopting it with blank committed text took the empty text | a settled unlisted reply stays until a row adopts it; a row without committed text (`None`) never beats streamed text | `an_unlisted_reply_survives_its_completion_until_a_row_adopts_it` (RED on `9b4d345077`) |
| P1 (advisor): `reset_window` after a stale, late-handled refusal reused revision numbers, so a batch made for other rows could apply (its fuzzer: 277 non-gap refusals over 200 seeds with 1 in 8 batches corrupted) | revisions are never reused: a reset goes from the native revision to above every revision handed out | `late_refusals_never_let_a_stale_batch_apply` (wire model, late refusals; RED: `duplicate_id`) |
| P1 (advisor): a new `CardIndexes` restarts instance revisions, so a reused row kept a stale body | child rows compare the card by content | `a_new_card_index_never_leaves_stale_rows` (RED: `running` for a failed card) |
| P2 (Terra): placed cards outside any child list never updated | `apply_index_notifications` re-reads placed cards on every call, documented as "call after every index change" | `a_placed_card_outside_any_list_still_updates` (RED) |
| P2 (Terra): finished latch leaked to a new stream generation or another binding | a replace after a settle starts a new generation (new `seq`, not finished); the latch is keyed by row, `seq` and binding | `finished_belongs_to_one_stream_and_one_binding` (RED) |
| P2 (Terra): `validate` accepted numbers past 2^53-1 | lane ends and diff counts are checked against `MAX_SAFE_INTEGER` | `numbers_past_the_largest_safe_integer_are_refused` (RED) |
| P2 (Terra): Markdown compared the whole text per token at `f40d5385d4` | a pure append pushes only the new text (`9b4d345077`) | `markdown_reads_each_streamed_byte_once` (28K units, each byte fed once, no reset) |
| P2 (Terra): `op_cost` is an estimate | documented: a budget is a target; the first op always goes; a move goes whole | - |
| P2 (advisor): an empty final text could never replace a draft | `Some("")` is committed text and wins after the settle; `None` means not known yet | `an_empty_final_text_replaces_the_draft` (new behaviour) |
| P2 (advisor): an unseeded projector took any first batch | it starts at core revision 0 and refuses a later batch with `ChangeGap` (seed first) | `a_projector_opened_mid_stream_must_seed_first` (new behaviour) |
| P1 surface (advisor): types P12-8 cannot mirror | `InvalidRowReason` enum, `ProjectionError::InvalidRow { id, reason }`, `FeedEntry::Row(EntryRow)` without a `Box`, follow titles as `Vec<FollowTitle>`; `markdown()` / `scope()` stay Rust-side | `the_public_surface_is_owned_and_thread_safe` |
| Tests (advisor) | a fresh-projector oracle for card and follow rows at the end of the random and late-refusal tests; seeding while a hidden slot and an unlisted reply stream, and recovery after `TextMismatch` | `seeding_mid_stream_shows_live_and_hidden_rows_and_recovers_from_a_mismatch` |
| P3 (Terra): the reducer port's domain | documented: JSON integers only, well-formed UTF-16 | - |

Not taken: allowing only one batch in flight (the advisor's alternative to non-reused revisions). Not done here: replaying
`tests/fixtures/projection-row-batches.json` through `reducer.ts` in `contract.test.ts`, because `apps/mobile/**` is outside this
lane; P12-12 should add it.

For P12-12 / P12-13 (advisor): P12-8's `drain_changes` hands every batch to one JS drainer. The facade must hold the core,
`CardIndexes` and the projectors under one lock, fan every drained batch out to every projector, seed in the same critical
section, and call `apply_index_notifications` after every index change. After `ScopeRemoved` a projector stays inert:
reopening a scope means a new projector (and `reset_window` on the native feed).

## C gate round 2 (final round): FAIL (Terra), three lifecycle P1s fixed forward

Terra round 2 on `c48466a871` confirmed every round-1 fix with targeted coverage and found three P1s in how a projector
starts, stops and recovers. Each was checked against the code and fixed; the review rules allow two rounds, so these fixes
are verified by tests and the gates below, not by a third review.

| Finding | Fix | Proof |
|---|---|---|
| P1: a new projector for the same native view restarts revisions at 0, so a batch of the old projector still on its way can apply to the new rows | `RowProjector::for_view(scope, options, native_revision, issued_floor)` starts with an empty `resetWindow` from the view's revision and never issues at or below the old projector's `issued_revision()` | `a_projector_taking_over_a_view_refuses_the_old_ones_batches` (new API) |
| P1: replacing `CardIndexes` with a fresh one tells no list, so old child and follow rows stay | `refresh_cards(&indexes)` re-reads every child section, placed card and follow section; documented for reconnects and account switches | `replaced_indexes_clear_the_card_rows_they_no_longer_hold` (empty and disjoint fresh indexes, children and follows; new API) |
| P1: a re-seed after a gap forgot settled text the core no longer holds (a completed unlisted reply waiting for its row) | `seed_streams` keeps streams the core no longer holds as settled (as `ItemCleared` / `SourceReset` do); the core's text wins for the streams it holds | `a_reseed_keeps_text_the_core_no_longer_holds` (fails with seeding mutated back to forgetting) |
| P2: revisions past 2^53-1 | `drain` issues nothing once the view reached `MAX_SAFE_INTEGER` | `no_revision_past_the_largest_safe_integer` |
| P3: module docs still said `fromRevision + 1` | updated | - |

## Check (C): verification on the final head

Fresh on mac-studio at the head this PR opens with (observed, every gate after the last code change):
- `cargo fmt --all --check`: exit 0.
- `cargo test -p goat2-client-core`: 15 test binaries, 0 failures (projector 33, golden 2, stress 2, contract 5, and every
  existing core suite).
- `cargo clippy -p goat2-client-core --all-targets --no-deps -- -D warnings`: exit 0.
- `python3 scripts/check-layers.py --manifests`: 59 crates, 0 layer violations (the brief's `node scripts/check-layers.ts` does
  not exist; the Python script is the repo's layer check and runs inside `pnpm check:ratchets`).
- `pnpm check:ratchets`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: `goat2-client-ffi` build with this change (P12-8 #5476 is not merged; its `TextSnapshot` mirror needs `base_utf16`).
NOT RUN: replay of `tests/fixtures/projection-row-batches.json` through `reducer.ts`, Swift and Kotlin (outside this lane's paths).
NOT RUN: iOS / Android builds and simulator evidence: no app code changes; nothing links the projector yet.
NOT RUN: full CI (`scripts/ci-full.sh`): batch-only per repo policy.
