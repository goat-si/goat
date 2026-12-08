# Lane goat2_perf_host_push

What one phone receives from its home host, and the host side of the fix. Rows PERF-P0-05/08, PERF-P1-03/05
(`docs/backlog/P0.md`, `P1.md` "Performance"). Inputs: the host proposals in `goat2_perf_mobile_shell.md` (known
cards on resume, batching live card updates) and `goat2_perf_renderer.md` (host launch fold summary). The phone side
is lane goat2_perf_mobile_fleet. Class C4 (contracts, cards stream with remote machines): full review.

## Step 1: what a phone receives today (goat2 `ea6e6be6d`)

### Live host, phone subscription set

A read-only UI client on the live GOAT 2 host of `cursor` (nightly 20261204.1) subscribed to what the phone's
session subscribes to (`subscribe_cards {includeRemote: true}`, projects, inbox, fleet, host_status, settings,
memory, providers) and counted frames and bytes per type (probe: `~/.cache/goat2/scratch/perf_host_push/probe2.cjs`).
The host's fleet held 23 machines with 21 running threads; cards came from 5-8 machines, because the client holds
only 8 machines "visible" (`packages/v1/client-runtime/src/goat2/fleetInterest.ts` `slice(0, 8)`).

| Frame (600 s, 2026-12-04 18:22 UTC) | live frames | bytes | per second | bytes/frame |
|---|---|---|---|---|
| `fleet` (whole snapshot) | 227 | 2,959,261 | 0.38 | 13,036 |
| `memory_status` | 12 | 93,576 | 0.020 | 7,798 |
| `card_changed` (remote) | 34 | 73,062 | 0.057 | 2,149 |
| `card_changed` (local) | 5 | 11,197 | 0.008 | 2,239 |
| `host_status` | 22 | 13,495 | 0.037 | 613 |
| `cards_caught_up` | 2 | 1,328 | 0.003 | 664 |
| subscribe (one-off) | 395 cards + providers | 813 KB + 172 KB | | |

(`usage`, 146 KB per frame once a minute, is not on the phone: the phone sends no `subscribe_usage`.)

- **Fleet** is 64 % of the live bytes: 201 of 227 frames differ from the previous one only by `lastSeenAt` and
  telemetry samples. `subscribe_fleet_summary` already sends deltas without those ticks: in a 300 s run beside it,
  4 `fleet_delta` frames (1,211 bytes) against 113 `fleet` frames (1,458,937 bytes). No host change needed; the
  phone lane switches its fleet interest to it.
- **Cards**: 221 of the 395 cards are launched threads; in a 300 s run every one of the 14 live card changes was a
  launched thread's, and 10 of them changed only `cardSeq, appliedSeq, updatedAt, latestAnswerExcerpt`
  (29 of 39 in the 600 s run). A closed launch group shows none of those fields.
- **Cursor**: the 600 s run got 2 live `cards_caught_up` for 39 card changes. A later caught_up goes out only when a
  machine syncs, joins, leaves or its truncation changes (`RemoteSide::on_event`), so the phone's cursor stays at
  subscribe time and a reconnect replays every change since.

### One running thread

From the 96 runs in this host's own logs (`~/.goat2/threads/*/goat.jsonl`, line types and times only): a run writes
29 lines in 104 s (median), 0.25 lines/s median, 0.47 p90. Every line moves the card (`appliedSeq`, `updatedAt`,
`cardSeq`), and the host sends every card version to every cards subscriber (`cards()` in
`crates/goat2-host-ws/src/ws/mod.rs`): one `card_changed` of 2.1-3.3 KB per line, whether or not the phone shows
anything that changed. Run start and end also move the fleet work counters (one 13 KB `fleet` frame each with 23
machines) and `host_status` admission. Streaming text itself (`text_append`) goes only to a phone that has the
thread open.

At fleet scale: 25 machines with 3 runs each make 75 running threads, 19-35 `card_changed` per second
(40-115 KB/s) to a phone that relays all of them.

## Step 2: contract (capability `push/1`, off)

`crates/goat2-contracts/src/push.rs`, `subscribe.rs`; generated into `packages/contracts-rs`. A host advertises
`push/1` in `phone_hello.hello.capabilities` and as `host_status.push`; a client sends none of the frames or options
below to a host without it, and a client that sends none gets exactly today's frames (old phones keep working).

| Piece | Wire | Effect |
|---|---|---|
| (a) coalescing | `set_push {coalesceMs}` (0 or 100-2000; phones 300) | per connection: card frames held at most `coalesceMs`, newest version per (machine, thread), a flush of several = one `cards_changed`; each flush ends with one `cards_caught_up` (`delta: true`: only moved remotes); any other frame of the subscription sends what is held first; threads with a `subscribe_thread` on the connection are never held; fleet/host_status/memory/usage at most one frame per `coalesceMs` |
| (b) launch fold (retired 2026-12-09: no client opted in; removed with its frames, devlog 2026-12-09-unwired-frames-ratchet-lock) | `subscribe_cards.options.foldLaunched`, `options.open`, `set_cards_open {subId, open}`, `launch_fold {subId, launcher, summary?}` | a launched thread folded under a closed launcher gets no frame for a change only in `ROUTINE_CARD_FIELDS` (cardSeq, appliedSeq, updatedAt, latestAnswerExcerpt, contextUsage); `launch_fold` carries counts by GOAT 1 state (attention, working, finished), unread and up to 8 dots; opening a group sends its threads' current cards |
| (c) known cards | `subscribe_cards.options.known {epoch, remotes[{nodeId, epoch}], cards[{threadId, nodeId?, cardSeq}]}` with `after: null` | the answer skips cards the client holds at the same cardSeq and generation, and sends `card_removed` for listed cards gone |

Bounds: `known.cards` <= 20,000, `known.remotes` <= 256 sorted by nodeId, open sets <= 256, `cards_changed` <= 256
cards, `launch_fold.dots` <= 8. `CardsOptions::check` states what serde cannot.

## Host (`WsOptions.push`; on by default since the phone consumes it, `GOAT2_PUSH=0` turns it off)

`crates/goat2-host-ws/src/ws/push.rs` (connection policy, held cards), `push_fold.rs` (launch fold, pure, unit
tested), `ws/mod.rs` `cards()` (hold, flush, per-flush `cards_caught_up`, known cards in `cards_answer` and
`RemoteSide::answer`), the four snapshot feeds (pace), `phone.rs` (capability in `phone_hello`, frame policy:
`set_push` session control, `set_cards_open` read scope).

Rules kept: a held card never passes another frame of its subscription (removals, resets, bots, caught_ups and
`launch_fold` flush first); an answer for the client's cursor drops what is held (it covers it); the remote catch-up
after a lagged hub receiver flushes first (its delivered marks count held cards); a caught_up's local part never
goes back (`advance_local`); a client that sends no opt-in gets the same frames as before (the existing 181 host-ws
tests, unchanged, plus `a_host_without_push_keeps_todays_frames`).

Launch fold, from GOAT 1 `foldsUnderLauncherRow` / `ownLaunchLift` (launchFold.ts, threadLaunchState.ts @
916b5ccc1b2): `launch` records only, `delegate_task` only from another machine, no subagents, not pinned. Where GOAT 1
unfolds live work under a snoozed launcher or unsettled work under a settled one, a snoozed or settled launcher folds
nothing here, so a thread that may show its own row always gets every frame. A routine change of a folded thread is
withheld until a non-routine change, an open of its group (`set_cards_open`) or of itself. The fold treats only
the versions an answer actually sent (or `known` confirmed) as the client's: after a resume from a cursor, a folded
thread's next change goes out and opening its group sends its current card (review R1 P1s, fixed with
`fold_summary_follows_a_removal_and_opening_after_a_resume_sends_the_card`, red on f8d334302). A removal or a
machine reset sends the launcher's new summary at once. A launcher that stops folding (snoozed, settled, removed) or
a new answer releases its children's withheld versions at once (review R2 P1,
`a_snoozed_launcher_releases_its_childrens_withheld_cards`, red on 68967a600). Card frames of different cards may
go out in either order (an open thread's card goes out at once, before other cards' held versions; review R2 P2,
stated in the contract); every other frame of the subscription still follows what is held.

Not lifted from GOAT 1 (summaries are host-side and per launcher card): the owner-row resolution for a launcher
that is itself a subagent (launchFold.ts:119-145; the host keys the summary by the launcher's own card), delegated
subagent attention and idle background work in a thread's state (threadLaunchState.ts:36-46), and the selective
unfold under a snoozed or settled launcher (:92-100; here such a launcher folds nothing, so every frame goes out).

### Before / after (same test, same scenario; `cargo test -p goat2-host-ws push -- --nocapture`)

| Scenario (`ws/push_tests.rs`) | today | push/1 |
|---|---|---|
| 6 running threads x 29 log lines (a median run), `set_push` | 174 frames, 105,556 B | 2 frames (`cards_changed` + `cards_caught_up`), 3,552 B |
| 3 folded launched threads x 20 lines, `foldLaunched` | 60 frames, 44,314 B | 0 frames, 0 B |
| home host relaying 25 machines, 200 cards, 75 running, 3 lines each, both | 225 frames, 159,050 B | 0 frames, 0 B |
| same, subscribe | 202 frames, 137,265 B | 227 frames, 152,340 B (+25 `launch_fold`) |
| 15 remote changes on 3 of 10 machines, `set_push` | 15 `card_changed` (no cursor move) | 2 frames, 1,886 B; caught_up 349 B (delta) against 792 B whole; resume from the merged cursor replays 0 cards |
| cold subscribe, 41 cards, client holds 40 (`known`) | 42 frames, 24,602 B | 3 frames, 773 B |
| fleet, 5 changes in 100 ms, `set_push` 2000 | up to 5 frames | 1 frame, the latest |

Red first: the same tests with the host's `push` off (the contract slice's host) fail 7 of 8; with it on all pass.

## Status

- Contract slice (commit 1): types, fixtures, `tests/push_budget.rs`; host answers `set_push` / `set_cards_open`
  with `error`, ignores `options`, sends `push` false.
- Host (commit 2): landed off (e69e0467b). Default flip (branch goat2_perf_host_push_default): on unless
  `GOAT2_PUSH` is `0`, `false` or `off`; tests `push_is_on_unless_opted_out`, `ws_host_status_push_follows_the_switch`
  (default case) and the phone_hello assertion in `phone_ws_streams_cua_state_...` (goat2-host).
- Proposed for `docs/structure/30_wire.md` (owner edits it): the push/1 rows of the table above.
