# goat2_stall_banner_false: "No response from the model" while the agent works

Owner report 2026-12-05 18:38 KST (phone, Desk A `thr_9f2b03b53dda496a97c9a54ef4ff5644` on mac-studio): the composer
showed "No response from the model · Nothing since 6:27:47 PM. Stop ends the turn." while the agent was working.

## Cause (from Desk A's log)

- Last line before the banner: seq 5127 `item.completed` (thread.send) at 09:27:47.849Z, the banner's "6:27:47 PM".
- Ordinal 57 was taken and never stored; the next item (ordinal 58, a `grep` of the train gate log) ran at 09:42:07,
  six seconds after a steer was delivered at 09:42:01. That is Codex's built-in `sleep` (a `ThreadItem::Sleep`, which
  ends early when input arrives). Reproduced in this lane's own thread: a 2 s sleep took ordinal 65 and stored nothing.
- The Codex driver emits a live running item (`ItemStarted`) only for commands, MCP/dynamic tools, web search, image
  generation and compaction (`crates/goat2-engine-codex/src/engine.rs` `on_item_started`). A sleep produced no event,
  so the host saw nothing in flight (`has_running_items` false, no live subagent, no request) and after the 5 minute
  `silence_notice` published `providerWait {state: silent}`, which web and mobile show as the banner.
- Not the cause: Pen relay of remote cards (the mesh replaces a same-cardSeq card whose content changed,
  `crates/goat2-mesh/src/cards.rs` `changed`), and commands (their item/started arrives with a real start time).

## GOAT 1 at 916b5ccc1b2

- GOAT 1 has no silence notice without a retry. Its only stall watch is for an announced retry
  (`apps/server/src/orchestration-v2/ProviderRetryStallWatch.ts`): 15 minutes plus the retry delay (:15, :182-185),
  and **any event on the retry's thread** (`turn_item.updated`, `message.updated`, `node.updated`, `plan.updated`,
  :34-53) restarts the window; only a whole silent window is a stall (:186-192).
- GOAT 1's Codex adapter shows nothing for a `sleep` item (no "sleep" handling in `CodexAdapterV2.ts`).

## Choices (follow GOAT 1, no owner decision needed)

1. **A tool the turn waits on without an item is in flight.** New live-only `EngineEvent::ToolWait {turn_id, item_id,
   waiting}` (engine-api). The Codex driver sends it for `sleep` item/started (true) and item/completed (false); still
   no row, as in v1. The host's `ProviderWatch` counts an open one as pending (no silence while it lasts); its start
   is model output (v1 recovers on item/started), its end a sign of life.
2. **Any thread event is a sign of life** (v1 :34-53): an engine event of another turn of the thread (a late item, a
   native subagent's) now counts as activity for the run's wait (before: ignored). It never counts as a retry,
   recovery or tool wait of the run.
3. **A message reaching the thread is activity** (the owner's list: child/inbound messages): an accepted input (child
   report, follow-up, steer) while a run waits restarts the silence window and clears a shown notice.
4. **Clients hide a silence notice their own view contradicts** (web and mobile, same rule): a running item (provider
   retry rows excluded), or thread work later than `since` + 5 s (web: newest log line that is work, not
   `thread.changed`/`checkpoint`/`user.notified`; phone: `latestUserMessageAt`, the newest message from anyone; never `updatedAt`, which a pin or rename moves (light check P1)). The 5 s margin covers the host
   stamping `since` a few ms before that event's line is written. A real stall (nothing since, nothing running) shows.
5. Thresholds unchanged (5 min notice, 10 min retry budget, 15 min connection window). No copy change, so no locale work.

## Slices

- Rust (READY to Desk B): engine-api `ToolWait`, Codex driver, host-core `provider_wait.rs` + actor.
  Branch `goat2_stall_banner_false` @ `0b881d117c` (round 1 head `9c413e4434`); red-first commit `d271331b41` (event exists, ignored): 4 new tests red (host
  `a_tool_the_turn_waits_on_without_an_item_is_not_silence`, `an_event_of_another_turn_ends_the_silence_notice`,
  `a_message_reaching_the_thread_ends_the_silence_notice`; Codex `a_sleep_is_a_tool_wait_and_never_an_item`), green
  with the fix, plus unit `a_tool_the_turn_waits_on_is_pending_until_it_ends`.
- TS (self-landed): `apps/web/.../composer/providerWait.ts` + `ThreadComposerBannerStack.tsx`,
  `apps/mobile/.../threads/providerWait.ts` + `ComposerNotices.tsx` + `ThreadComposer.tsx`. Screen tests
  `ThreadComposerBannerStack.test.tsx` (web, jsdom) and `ComposerNotices.test.tsx` (phone, jsdom) red on the
  unchanged components, green with the change.

## Review

- Light check gpt-6.1-terra xhigh, round 1 CHANGES @ 9c413e4434 / 94233fafd9:
  - P1 phone used the card's `updatedAt`, which a pin or rename moves: fixed in f339a37e3c (`latestUserMessageAt`).
  - P2 a `ToolWait(true)` whose end never came kept the notice off for the rest of the run: fixed in 0b881d117c (model
    text settles open tool waits; a wait's end naming another turn still settles it). Red-first: host test
    `model_text_settles_a_tool_wait_whose_end_never_came` timed out on 9c413e4434, green on 0b881d117c.
- Round 2 APPROVE @ 0b881d117c and @ f339a37e3c.
- Fix forward (P2, round 2): the phone passes no `itemRunning` (its composer has no running items), so only a newer
  message hides a stale notice there; the host fix is what clears it.

