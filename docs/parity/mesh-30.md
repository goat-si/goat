# mesh-30: 30 machines, 10,000 cards, window return and reconnect (PRD perf.md #14)

The gate from PRD perf.md #14 (goat2-design c301485; `goat2-design/prd-src/perf.md:139-149`, "어떻게 잴지" `goat2-design/prd-src/perf.md:214-216`):
with 30 machines and 10,000 cards changing at 5% per second, hiding and returning the window, a burst of focus
events, a reconnect, a send-queue overflow (caught up in place) and an epoch change must cause no renderer long task
of 50 ms or more (so the 10,000-card reset after an epoch change renders within 50 ms), no unneeded stream
re-subscription, no notification banner on reconnect and a notification re-evaluation within 16 ms, and a first
interaction within 16 ms. The hidden window's streaming CPU is held to the budget of the
PRD's table: 5% for renderer, main process and host together (`goat2-design/prd-src/perf.md:203`). Phase 1
gates the browser's processes against the 5%; the fake host's own CPU is reported and not gated, because it
says nothing about goat2-host. Phase 2 gates all three against the real host.

Lane D owns the fake host and the runner; lane F owns the Playwright spec (`apps/web/e2e/mesh-30.spec.ts` on
`goat2_ui_mesh30`, its own Playwright config, outside the default suite).

**The fake host exists only to measure the renderer.** Its batching, cursor and epoch rules model the invariants
PRD perf.md #14 asks of a host. They are not the specification of goat2-host, and goat2-host must not be changed to
match them; goat2-host's own behaviour is set by its lane (E) against the PRD.

## One command

```sh
scripts/mesh-30.sh [--work DIR] [--out DIR] [--host fake] [--churn-every-ms N] [--batch-ms N]
```

1. Fails at once with `mesh-30 spec missing: apps/web/e2e/mesh-30.spec.ts` (exit 1) when lane F's spec is not
   in the checkout. It never passes without the spec.
2. Runs `scripts/disk-preflight.sh`, builds `goat2-parity-mesh-host` (dev profile), starts it and reads its ready
   line.
3. Runs `pnpm --filter @goat2/web exec playwright test e2e/mesh-30.spec.ts` (plus `--config` from
   `MESH30_PLAYWRIGHT_CONFIG`, or `playwright.mesh-30.config.ts` when that file exists in `apps/web`) with the
   environment below. A run still going after `MESH30_TIMEOUT_SECS` (default 900) is stopped and counts as exit
   124. On a timeout or an interrupt the runner stops the Playwright process and every process under it
   (`goat2-parity-mesh-host kill-tree`: TERM, then KILL after 3 s), so no Chromium is left behind.
4. Meanwhile samples CPU while the host's current phase is `hidden` (see "Phases and gates"). A sampler that fails
   leaves its report marked incomplete, and the CPU gate fails.
5. Reads `GET /metrics`, then writes `RESULT.md`, `RESULT.json` and the raw inputs (`metrics.json`, `spec.json`,
   `cpu.json`, `playwright.log`) to `--out` (default `<work>/result`). Scratch lives in `<work>/run` and is replaced on each run; `--work` defaults
   to `~/.cache/goat2/scratch/goat2_parity/mesh30`, and a reviewer passes its own folder.
6. Exits nonzero if any gate fails, including a nonzero Playwright exit; exits 124 after a timeout (RESULT is still
   written); exits 2 for `--host real` without `--observer-only` (slice B) or an unknown host mode. `goat2-parity-mesh-host gate`
   refuses to run without `--spec-exit`.

## Environment for the spec

| Name | Value |
|---|---|
| `MESH30_HOST_URL` | WebSocket URL (ws, 127.0.0.1, path /ws). Open the app with `?host=<url>&token=<token>` (`apps/web/src/host/transport.ts`). |
| `MESH30_TOKEN` | the host token (query `token=` or `Authorization: Bearer`, as goat2-host `goat2/crates/goat2-host/src/ws/mod.rs:100-117`) |
| `MESH30_CONTROL` | control and metrics base URL (http, 127.0.0.1) |
| `MESH30_OUT` | where the spec writes its JSON (below) |

## What the fake host serves

Every frame is a goat2-contracts value (`HostFrame`, `goat2/crates/goat2-contracts/src/subscribe.rs:1160`) serialized
with serde, as goat2-host sends it; a unit test and the integration test round-trip every frame they get through
goat2-contracts and compare the bytes.

- **World.** 30 machines, 10,000 cards (333 or 334 per machine), one epoch. The contracts have no machine field
  yet, so each machine is a project: cards carry `projectId` `mesh30-machine-01` ... `mesh30-machine-30` and ids
  `mesh30-m01-t0001` .... One card per machine starts as `needs_you` (a question) and never changes, so a client
  that re-announces old asks on reconnect shows a banner and fails the gate.
- **Churn.** Every `--churn-every-ms` (default 1000) 5% of all cards (500) change: each machine changes its share
  (16 or 17 cards) at its own moment, the 30 machines spread evenly over the period. A change sets `status` (idle,
  running, queued), `title`, `latestAnswerExcerpt`, `updatedAt`, `lastActivityAt`, `appliedSeq` and a new
  `cardSeq`.
- **Batching.** Changes that reach the host inside one window (`--batch-ms`, default 16, allowed 16-50) go out as
  one push: the window's `card_changed` frames, one per card with its latest value, written together and flushed
  once. The contracts have no multi-card frame, so a push is several WebSocket messages.
- **`subscribe_cards`.** No cursor: every card, then `cards_caught_up`, no `cards_reset` (as goat2-host answers a
  cold start). A cursor of the current epoch: only cards changed after it, then `cards_caught_up`, no
  `cards_reset`. A cursor of another epoch: `cards_reset {reason: epoch_changed}`, every card, `cards_caught_up`.
  A cursor past the end: `cards_reset {reason: invalid_cursor}`. Live batches follow.
- **Send-queue overflow is caught up in place** (PRD perf.md #6 "큐 초과 판정", owner 2026-11-29). When a
  connection's live queue passes `--queue-cap-bytes` (8 MiB), a subscription falls behind the batch stream, or
  `POST /overflow` is called, each cards subscription of the connection drops its queued frames unsent and is
  answered again on the same socket from the cursor of the last `cards_caught_up` the socket delivered: the cards
  changed since, each in its latest state (at most all 10,000), then a new `cards_caught_up`, written as one push.
  No close, no reconnect, no `cards_reset`; `cards_reset {too_far_behind}` would come only if that cursor could not
  be served (another epoch), which in the fake never happens without `POST /epoch`.
- **Everything else is counted, then refused, never faked.** `subscribe_thread` and `read_page` get
  `error {code: not_available}` (the fake host keeps no thread logs); every other subscription
  (`subscribe_projects`, `subscribe_settings`, `subscribe_providers`, `subscribe_inbox`, terminal, workspace, ...)
  is recorded as `subscribeOther` and gets `error {subId, code: not_available}` with the text "the mesh-30 fake
  host does not serve this feed"; `unsubscribe` is recorded; commands get `command_result` with `code: unavailable`,
  `reason: not_available`. `ping` every 30 s; `pong` is accepted.

## Control and metrics endpoint (`MESH30_CONTROL`)

All on 127.0.0.1, JSON in and out, CORS open so the page may call it too.

| Request | Effect |
|---|---|
| `GET /ready` | 200 `{"ready": true, ...}` once all 10,000 cards are loaded and churn has started; 503 before. The ready line also has `"ready": true` and is printed only then. |
| `GET /metrics` | the metrics below |
| `GET /phase` | `{"name", "at", "now"}`: the current phase |
| `POST /phase {"name", "at"?}` | marks a phase from `at` (ms since 1970, e.g. `Date.now()`; default: when the host got it). Phases are ordered by `at`; a phase lasts until the next one. Name 1-64 characters. |
| `POST /drop` | network drop: every socket goes away with no close frame (the browser sees 1006) |
| `POST /overflow` | send-queue overflow on every connection: each cards subscription drops its queue and is caught up in place (above). Nothing closes. Answers `{"ok": true, "connections": n}`. |
| `POST /epoch` | a real epoch change: a new epoch, every cardSeq numbered afresh, and every socket ends as on a host restart. The next subscribe with the old cursor gets `cards_reset`. |
| `POST /churn {"on": bool}` | churn on or off |

`GET /metrics` (all times ms since 1970):

- `phases[]`: `name`, `at`, `until`, `receivedAt` and the counts for that window: `subscribeCards`,
  `subscribeCardsWithoutCursor`, `subscribeCardsFull`, `subscribeCardsResume`, `subscribeCardsReset`,
  `subscribeThread`, `subscribeThreadRepeat` (a `subscribe_thread` for a thread the same connection already has
  subscribed and has not unsubscribed), `subscribeOther` (every other `subscribe_*` frame), `overflowRequests`
  and `overflowUnanswered` (overflows, and those no later written catch-up of the same subscription on the same
  connection answered), `catchUps`, `catchUpCards`, `catchUpLargest`, `catchUpResets` (catch-ups counted only once
  their push was written and flushed, the cards they carried, the largest one, and how many were answered with
  `cards_reset`), `catchUpCursorMismatches` (catch-ups that did not resume from the last `cards_caught_up` cursor
  written to that subscription on that connection; the log records each delivered cursor as
  `caughtUpDelivered`), `catchUpContentMismatches` (catch-ups that did not send exactly the cards changed after
  their starting cursor up to their own cursor, each once at its latest cardSeq; every `churnTick` logs the cards
  it changed with their new cardSeq, and every `catchUp` the cards it sent, its cursor and its frames),
  `catchUpUnbatched` (catch-ups that were not one push of their own: their frames are not their cards plus
  `cards_caught_up`, or the push written just before them on the connection is not theirs), `resetPushLargest` (the most cards in one written push that carried `cards_reset`), `framesDiscarded` (frames an overflow or an unsubscribe dropped unsent), `churnTicks`, `churnCards`, `batches`,
  `batchedCards` (machine reports and the cards they changed, batches published and their cards, all in the window),
  `livePushes`, `liveCards` (live churn pushes written to sockets, subscribe answers and catch-ups excluded),
  `churnOnAtStart`, `cardsReset`,
  `framesSent`, `cardsSent`, `pushes`, `connects`, `closes`, `controls` (control requests in the window).
  `unmarked` counts events before the first phase; `totals` counts everything.
- `connections[]`: `connectedAt`, `closedAt`, `closeReason` (`drop`, `epoch`, `client closed`, `write failed`),
  `phaseAtConnect`, every catch-up in `catchUps` (`at`, `phase`, `subId`, `after` cursor it resumed from, `cards`,
  `resetReason`, `trigger` `control`/`queue cap`/`lagged`), every `subscribeCards` (`at`, `phase`, `subId`, `after` cursor or
  null, `answer` full/resume/reset, `resetReason`), `subscribeThread` (`threadId`, `after`) and `subscribeOther`
  (`frame`, `subId`), and `framesSent`, `cardsSent`, `cardsResetSent`, `pushes`.
- `events[]` and `marks[]`: the host's whole event log (`at`, `conn`, `kind` with its fields) and its phase marks.
  Every count above comes from them, and the gate rebuilds the report from them with the host's own code: a report
  whose summaries (phase counts, totals, connections, controls, the current phase) differ from what its log gives
  fails "host metrics match their event log", and every other gate then reads only the rebuilt report. The report's
  `startedAt` must precede its first event and `now` follow its last event and every mark (an early `now` would
  shorten the last phase).
- `currentPhase`, `controls[]`, `eventsDropped` (events past the log's cap; the gate fails above 0), `world`
  (`epoch`, `epochChanges`, `cardSeq`, ...) and `churn`: the configuration (`everyMs`, `cardsPerPeriod`, `batchMs`) as the host was started,
  and, from the event log only, `on`, `ticks`, `cardsChanged`, `batches`, `batchedCards`, `largestBatch` and
  `batchWindowMedianMs` (each published batch records how long it was open).

## The spec's JSON (`MESH30_OUT`)

```json
{
  "phases": [
    { "name": "hidden", "at": 1795953600123, "visibilityState": "hidden", "longtasks": [],
      "notificationBanners": 0 },
    { "name": "focus", "at": 1795953604150, "longtasks": [{ "start": 1234.5, "duration": 61.0 }],
      "notificationBanners": 0, "firstInteractionMs": 4.2, "firstTaskMs": 6.1 },
    { "name": "drop", "at": 1795953606200, "longtasks": [], "notificationBanners": 0, "notificationReevalMs": 3.1 }
  ]
}
```

Every phase entry has `at`, the exact value it sent with `POST /phase` for that phase, so the gate can match the
spec's entries to the host's marks one to one: every occurrence of a gated phase the host marked needs exactly one
entry with its `at`, and an entry whose `at` the host never marked fails. Every phase entry also has `longtasks` (every `PerformanceObserver('longtask')` entry of the phase, each with a numeric
`duration` in ms; the gate counts those of 50 ms or more, and an entry without a non-negative numeric `duration`
fails the phase) and `notificationBanners` (banners shown in it). Per phase also:

- `hidden`: `visibilityState`, the `document.visibilityState` the app's page reported during the phase. It must be
  `"hidden"`; a second Playwright page in front of the app usually does not hide it.
- `return` and `focus`: `firstInteractionMs`, the measured first-interaction delay (a key press's input delay),
  and `firstTaskMs`, the delay of the page's first task after the window shows again or the focus burst starts
  (return work a key press can miss). Both at most 16 ms.
- `drop`: `notificationReevalMs`, the time the notification re-evaluation took on reconnect.
- `epoch`: `resetRenderMs`, the time from the `cards_reset` reaching the client to the reset cards on screen (at
  most 50 ms), and `cardsAfterReset`, how many cards the app shows after it (every card: 10,000).

Every delay is a non-negative number of ms (an explicit `null` is malformed). `firstInteractionMs`, `firstTaskMs` and `notificationReevalMs` are optional in other
phases, but gated wherever they are reported. Phases with the same name are taken together (each entry must carry its fields). The spec marks each
phase with `POST /phase` using the same name and the same `at`, so the host's counts and the spec's cover the same
window.

## Phases and gates

| Phase | What the spec does | Gates |
|---|---|---|
| `boot` | load the app, wait for 10,000 cards | not gated, except that a delay it reports (like any other phase) must be a valid number within its budget |
| `hidden` | hide the app (its page must report `visibilityState: "hidden"`) | no long task, no banner, no stream re-subscription, the browser's streaming CPU <= 5% (fake host reported, not gated) |
| `return` | back to the app | no long task, no banner, no stream re-subscription, first interaction and first task <= 16 ms |
| `focus` | a burst of focus events (CDP focus emulation) | no long task, no banner, no stream re-subscription, first interaction and first task <= 16 ms |
| `drop` | `POST /drop`, wait for the reconnect | no long task, no banner, notification re-evaluation <= 16 ms; `POST /drop` called in the phase; a connection closed by the drop and a new connection opened in the phase, whose first `subscribe_cards` resumes from the last cursor delivered to the dropped one; every `subscribe_cards` with a cursor and resumed; no `cards_reset` |
| `overflow` | `POST /overflow`, wait for the catch-up to render | no long task, no banner, no stream re-subscription; `POST /overflow` called in the phase; every overflow answered by a written in-place catch-up (at least one) that resumed from the last cursor delivered to
that subscription and sent exactly the cards changed since, once each at their latest cardSeq, in one push of its
own (in the whole run), none with `cards_reset`, none larger than the 10,000 cards; no close, no connect, no `cards_reset` |
| `epoch` | `POST /epoch`, wait for the reconnect and the 10,000-card reset to render | no long task, no banner, `resetRenderMs` <= 50 and `cardsAfterReset` = 10,000 (the renderer's side; lane F's store fix); `POST /epoch` called; `cards_reset` on the next subscribe, written in one push with every card |

"No stream re-subscription" means no `subscribe_cards`, no other `subscribe_*` frame, and no `subscribe_thread` to
a thread the connection already has subscribed. A first `subscribe_thread` (opening a thread to measure an
interaction) is allowed.

Also gated: the Playwright exit code; every phase above present in both the spec's JSON and the host's marks;
`cards_reset` zero outside the `epoch` phase; `eventsDropped` zero; and the workload itself. The gate does not
trust a smaller world or a summary: the host must report `ready` and have logged it, 30 machines and 10,000 cards, churn configured at
5% of the cards per second or more in 16-50 ms batches, the median batch window the log shows between the configured window less 1 ms
and plus 10 ms (a window never closes early; timers may run late), and churn totals equal to the sum of the windows' own
events. Each of `hidden`, `return`, `focus` and `overflow` must have begun with churn on and never turned it off,
changed and batched at least 80% of 500 cards per second of its own length (less two machine reports for its
edges), logged at least 80% of 30 machine reports per second (30 machines, each once per second), and
delivered that churn floor in cards (live churn, plus the catch-up in `overflow`) to every connection that held a
cards subscription through the whole window, with at least one such connection. The reset checks compare with 10,000 cards, never with the size the
host reports.

**CPU.** The sampler adds up the CPU time of every Chromium process under the Playwright run (renderers, the
second page's included, and the browser's main, GPU and utility processes; the Playwright test runner itself is not
counted) and of the host process, as CPU time over each `hidden` window: `/proc/<pid>/stat` on Linux, `ps -o time`
on macOS. The gated sum is the browser's processes (renderers, main and helpers); RESULT reports the renderer,
other browser and fake host shares beside it, and the fake host's share is not gated. The gate recomputes
every percentage from the process CPU times over the span of the window's timestamps (the only denominator and
the only duration it uses), requires the reported length to agree with that span within 50 ms, and matches windows to the host's `hidden` phases one to one (a window covers a phase when it opened within a second
of the phase's start and closed within a second of its end): every hidden phase needs a window of its own, and a
window cannot cover two phases, and without host
metrics there is no CPU result. A window counts only if it lasted at least 2 s with at least 3 samples and saw a renderer, the browser's main process (no `--type=`, started
with a remote-debugging pipe or port; a helper process does not count) and the host process whose pid the report names (no other process may be marked as the host). Against
the fake host the host share is the fake's own CPU, which says nothing about goat2-host; phase 2 measures the real
one. In an Electron run (lane G), the main process is the Electron main process.

## Notes for lane F

- The web client's resume cursor is the one from its last `cards_caught_up` (`goat2/apps/web/src/host/store.ts:90`,
  `goat2/apps/web/src/host/client.ts:167`); live `card_changed` frames do not move it. After a long live period a
  reconnect therefore asks for every card changed since boot: at 500 changes a second that is most of the 10,000
  cards after a minute or so. That is a resume, not a reset, so the cursor gates pass, but it is a large burst for
  the long-task gate.

## Send-queue overflow: the owner's rule, and goat2-host today

The owner ruled on 2026-11-29 (`goat2-design/prd-src/perf.md:157-158`, PRD perf.md #6 "큐 초과 판정", and the decisions
row): an overflowed subscription is neither disconnected nor reset. The host drops that subscription's queue and
catches it up in place from the client's last delivered cursor: on the cards stream only the cards changed since,
coalesced to their latest state (never more than all cards); on a thread stream the items after the cursor.
`cards_reset {too_far_behind}` comes only when the host cannot serve that cursor (an epoch change, or a cursor past
what it keeps); the card index keeps each card's latest state and `cardSeq`, so normally never. #14 invariant 6 now says the same (`goat2-design/prd-src/perf.md:147`); an
earlier reading of it as "disconnect and resume by cursor" is replaced. The
mesh-30 gate asks for no `cards_reset` per overflow and the catch-up as one batch; separately the renderer must still
render a 10,000-card reset within 50 ms, which the `epoch` phase gates.

The fake host follows that rule, and it is the rule, not the fake, that phase 2 measures goat2-host against.
goat2-host on this lane's base still resets in place: it drops the subscription's frames, waits for the queue to
drain and sends `cards_reset {too_far_behind}` plus every card on the same socket
(`goat2/crates/goat2-host/src/ws/mod.rs:570-578`, `goat2/crates/goat2-host/src/ws/mod.rs:630-640`). Lane E's
`goat2_host_resume_cursor` changes it to the catch-up above.

## Phase 2 (Part 4)

### Phase 2 slice A2: remote link drop

After the initial churn window the observer saves a boot `/debug/mesh` snapshot and asks the fake
remotes to cut all open TCP links without WebSocket close frames. It waits up to 60 seconds for all
30 to catch up again and for a newer remote card change, observes another five seconds of churn,
and saves the final snapshot. The remote event log gates each reconnect and checks that its first
resubscribe uses the last `cards_caught_up` cursor sent before the drop. The observer gates zero
`cards_reset` frames during the drop phase and newer remote card churn. Both host snapshots must
pass the dial-limit recount, including the incomplete-history check.

### Phase 2 slice A1: how to run

With the R-D mesh host changes present, run
`scripts/mesh-30.sh --host real --observer-only --work DIR --out DIR` (`DIR/run` is replaced on each run).
The observer checks 30 synced remotes, 10,000 stamped cards, live churn, resets, dial limits and
fresh subscriptions; `RESULT.md` and `RESULT.json` contain the results. This does not run the
renderer or reconnect scenarios.

The dial limit (at most 4 dials in flight, perf.md #14 invariant 3) needs both the host's own `maxDialsInFlight` <= 4
and an independent recount from `GET /debug/mesh` history. Since goat2 7751d5cb066 every dial carries the host dial
gate's order (`startedSeq`, `endedSeq`, `releasedSeq` from one counter); a dial holds a slot over
`[startedSeq, releasedSeq)` (no `releasedSeq` yet: still held), and the recount is exact. A history where only some
dials carry `startedSeq` (or any dial carries `endedSeq`/`releasedSeq` without it), a release or end at or before its
start, an end without its release, a value repeated anywhere in the history (all come from one host-wide counter),
or invalid timestamps fails. Since goat2 b95bf1705fd the host writes `releasedSeq` as soon as its gate frees the slot,
also by the 5 s hold while an open is still pending (before `endedSeq`), so a dial without `releasedSeq` holds its
slot. Since goat2 51a55993762 a freed slot always shows its releasedSeq (the release race is fixed); an ended dial without releasedSeq still fails. Without any order (an older host) the recount falls back
to millisecond bounds: ends first at equal times gives the lower bound, starts first and zero-length dials the upper;
it passes only when the upper bound is <= 4 and is reported inconclusive, never passed, when only the lower bound is.
The host keeps the last 32 dials per machine beside `dials`, the total since its link started: a machine whose
history is shorter than `dials` (or has no `dials`) has lost dials the recount can't see, so the gate fails as
"dial history incomplete". Slice A2's reconnect phases read `/debug/mesh` once per phase for that reason.

The same runner, `scripts/mesh-30.sh`, will drive the real goat2-host with 30 fake remote machines behind it, so
that host-side invariant 6 (`goat2-design/prd-src/perf.md:145-147`) is measured in real code: reconnects to the
remote machines jittered with at most 4 at once, remote card changes merged into 16-50 ms batched diffs, and
`cards_reset` only on a real epoch change, including after a send-queue overflow. The host start is a pluggable
mode: `--host fake` starts `goat2-parity-mesh-host`; `--host real --observer-only` runs slice A1, while
`--host real` alone is reserved for slice B. Phase 2 will add a start function that launches goat2-host with the fake remotes and sets the same four
values (`MESH30_HOST_URL`, `MESH30_TOKEN`, `MESH30_CONTROL`, host pid); the spec and `RESULT` stay as they are, and
the phases above keep their gates, with one difference in what drives them and one phase added:

- `epoch` (a local epoch change): goat2-host's own store epoch changes (its index is rebuilt), so the UI gets
  `cards_reset` with every card, as gated above.
- `remote-epoch` (new in phase 2): `/epoch {nodeId}` changes one fake remote's epoch. The UI gets no
  `cards_reset` of any kind, neither a full one nor one scoped to that machine (`CardsReset.machine`); its frames
  touch only that machine's cards (`card_changed` and `card_removed`, none if nothing differs) in the normal
  batches. goat2-host absorbs the change in that machine's projection (R-D, 2026-11-30).

A machine-scoped `cards_reset` (`machine` set, only to a subscription with `includeRemote`;
`goat2-contracts/src/subscribe.rs`, `HostFrame::CardsReset`) is allowed only when that machine's cursor entry
cannot be served (goat2-host restarted, so its projection has a new generation, or the entry is older than the host
keeps) or the machine left the mesh. Phase 2 therefore counts machine-scoped resets apart from full ones and fails
any of them outside a phase that causes one: `/epoch {nodeId}`, `/drop` of remote links and the overflow catch-up
cause none. A remote leaving the mesh (one reset for that machine, no cards after it, gone from the next fleet frame)
is its own phase, `remote-leave`: the runner calls goat2-host's `POST /debug/mesh/remove {nodeId}` (behind the
same test switch; R-D slice S10), and the gate expects exactly one machine-scoped reset for that machine with no
card of it after (S10's promise). That the machine is gone from the next fleet frame is gated only when the fleet
frame listed the remotes before the remove; that listing is R-E's goat2-fleet wiring (today the real host answers
`subscribe_fleet` with `not_available`), and until then the check is reported as not measured.

Which subscription sees remote cards (R-D, 2026-11-30): only a `subscribe_cards` with `includeRemote: true` gets the
remote machines' cards and their machine-scoped resets; without it a client sees local cards only, as today. The
app's web client sets it since goat2 94b68840f5d (`apps/web/src/host/client.ts`, lane F): a machine-scoped
`cards_reset` drops only that machine's cards and its `cursor.remotes` entry and marks the machine replaying until
the next `cards_caught_up`. In phase 2 the runner's observer client also subscribes with `includeRemote: true`, and
the host-side gates (batch windows, resume cursors, resets, reconnect jitter and the 4-dial limit) read that
subscription; the renderer gates (long tasks, delays, hidden CPU, the reset render) read the app, which then sees
the 30 machines' cards. Against the phase 1 fake host, which has no remote machines, `includeRemote` changes nothing.

The control endpoint then belongs to the fake remotes: `/drop` cuts the UI socket or the
remote links, and `/metrics` adds per-machine reconnect times so the 4-at-once limit and the jitter can be gated.
Agreed with R-D (2026-11-29): goat2-host reaches each fake remote over one WebSocket speaking the same `HostFrame` /
`ClientFrame` wire, chosen only by `GOAT2_MESH_REMOTES=<file>` (`[{nodeId, name, url, token}]`, a test-only switch
refused in a release build); the fake remotes stay in goat2-parity, one process serving 30 listeners, each machine
its own epoch, 333 or 334 cards and its own churn. goat2-host resubscribes each remote with that remote's last
delivered cursor. One remote's epoch change (`/epoch {nodeId}`) reaches the UI as `card_changed` and `card_removed`
for that machine's cards only, in the normal batches, and never as a UI `cards_reset`. Behind the same switch
goat2-host offers `POST /debug/overflow` (one UI connection) and `GET /debug/mesh` (per remote dial start,
connected and failed times, the cursor sent, and the most dials in flight). The 16-50 ms batching is measured by an
observer UI client on goat2-host's WebSocket. The runner's `/overflow` then calls goat2-host's `POST /debug/overflow`
for the app's UI connection, and the gate checks what follows on the same socket: only the cards changed since the
client's delivered cursor, in one batch, and no `cards_reset`.

## Measured (fake host alone)

At the defaults (dev build, Apple M-series laptop, one client reading as fast as it can, 30 s): host CPU 1.6% of
one core, 30 pushes/s, 500 card frames/s, 30 machine reports/s. The largest batch (85-99 cards) came at the first
subscribe, while the 10,000-card snapshot held the world and several machine reports came due together. With a
headless Chromium page that parses every frame, the renderer used 1.5% CPU over a 6 s `hidden` window.
