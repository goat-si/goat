# Bot "no response" on Codex (goat2_fix-bot-codex-no-response)

## Goal

A bot running on the Codex provider never answers a person with "no response", an empty answer or silence. Each
person's message gets the bot's real answer. If the run wrote none, the bot gets an honest line instead, and the bot
chat never shows a placeholder as the bot's reply.

## Baseline & Audit Evidence

Baseline `origin/goat2` ed6cc456f9 (2026-12-12).

- Reported (owner, C2/C3 brief): Codex bots sometimes answer with `no response` or an empty answer.
- Inferred from reading code, confirmed by RED tests below:
  1. `crates/goat2-engine-codex/src/engine/actor_notifications.rs` (`ItemCompleted`) forwarded every completed
     `agentMessage`. Codex can close a turn with a second, empty `final_answer` after the real one. GOAT 1 dropped it
     (origin/dev `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts` ~4800-4830, test "suppresses a trailing
     empty final answer after a non-empty final answer"); GOAT 2 did not.
  2. `crates/goat2-host-core/src/core/actor/engine_events.rs` set the run's `last_answer` from every non-commentary
     assistant message, blank ones included, so (1) replaced the bot's answer with "". `finish.rs` (cut items) did the
     same for a blank cut message.
  3. `crates/goat2-host-bot/src/bot/guards.rs` `run_finished`: a completed run with an empty answer sent nothing, so a
     person's message got no reply at all. A model told by the brief to "end your turn silently with NO final message"
     (`crates/goat2-host-ports/src/bot/prompts.rs`) that cannot end without text (Codex) writes `NO_REPLY` or
     "No response." instead, and the guard sent that as the bot's result (to the chat and to channels).
  4. Web (`apps/web/src/timeline/projectThread.ts`, `apps/web/src/bot-home/botChatText.ts`) and the phone
     (`packages/client-runtime/src/goat2/threadProjection.ts`, `threadProjectionUserNotified.ts`) showed such a
     placeholder as a bot bubble (Terra read-only audit, confirmed by RED tests).
- Audited, no change: `providerWait` silence (host `crates/goat2-host-ports/src/core/provider_wait.rs`, actor
  `waits.rs`). A finished run clears `silent`, and running items and live subagents count as pending work. On the
  phone, `ThreadComposer.tsx` passes only `latestUserMessageAt` to `providerWait`, so a stale silent card can
  outlive visible tool activity. That is a stale-card gap, not this bug (open gap below).

## Decisions

- Engine: a blank `final_answer` after a non-empty one in the same Codex turn is no item (GOAT 1 parity). A first blank
  final answer still passes (GOAT 1 emits it too) and the host ignores it.
- Host: `last_answer` takes non-blank assistant text only.
- Guards: one whole-reply rule, `goat2-host-kit::push::silence::is_no_reply_placeholder` (silent markers plus "no
  response", "no reply", "no final message" and the like, wrapped in brackets, emphasis or quotes; never backticks, never
  prose that only mentions one). A placeholder is no answer. For a person's message the run completed without answering:
  - work handed on (child thread not ended, running or queued work-ledger entry, open agent ask, PR watch, schedule
    created in the run): nothing, unless the message never got a receipt, then the working line;
  - otherwise, the honest line `SESSION_NO_REPLY` in the person's language (`ReceiptLang::session_no_reply`).
  A worker's wake that says nothing stays quiet, and its child fallback still reports.
- Prompt: the two "end silently" rules now say "if you must write one, write exactly NO_REPLY".
- Clients: `@goat2/client` `isBotNoReplyPlaceholder` (the host rule's twin) hides a placeholder assistant message and
  a placeholder result on bot threads, on Web and on the phone.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-bot-codex-no-response | C2/C3 lane | engine-codex, host-core, host-bot, host-kit, host-ports prompt, web, client-runtime | (filled at push) |

## Verification Proofs

RED first (each failed on the baseline code, for the reason named), then green on the branch:

- `cargo test -p goat2-engine-codex --test engine a_trailing_empty_final_answer_after_the_answer_is_not_an_item`:
  RED (both blank final answers were items), green.
- `cargo test -p goat2-host --test bot_runtime` (4 new tests): RED. `NO_REPLY` was sent as the bot's session result,
  also after an ack and a running worker; the trailing empty answer and a run with no reply left the person with no
  line. Green.
- Web vitest `projectThread.test.ts`, `botChatText.test.ts` and client-runtime
  `threadProjection.botNoReply.test.ts`: RED (placeholders shown), green.
- Playwright `apps/web/e2e/bot-no-reply.spec.ts` (scene `?fake=bot-no-reply`, Light and Dark): RED with the
  projection fix taken out, green.
- Pre-existing, not this change: `goat2-engine-codex --test engine` decline_and_session_allowance,
  session_allowance_ends_on_a_mode_round_trip and a_late_session_answer_across_a_mode_round_trip_records_nothing fail
  the same way with this branch's engine source diff taken out ("acceptForSession is not allowed for this command
  approval").

Review round 1 (Codex gpt-6.1-terra, high) on a777170e6c: CHANGES, three P1s. All three are fixed, each with a test
that failed on a777170e6c and passes now:

- The engine dropped a blank final answer even when that item had streamed non-blank text, so the host was left with a
  live stream that never completed (and stored it as interrupted). Now an item that streamed text still completes; the
  host keeps no answer from a blank item. Covered by the engine test (`msg-streamed`) and the host trailing-answer test.
- The guard cleared a waiting child report on the raw final text, before the repeated ack and the placeholder were
  stripped, so "<ack> NO_REPLY" lost the worker's report. It now decides on the stripped text, and an owed result
  settles the report only once it is written (`a_placeholder_after_the_ack_keeps_the_child_report`).
- Any child that had not ended counted as work handed on, so an idle one could hold back the honest line. Only a child
  at work counts: a run going, or a card that is queued, running or waiting on the person
  (`an_idle_child_is_no_work_handed_on`).
- P2, fixed: the line's language is the oldest owed message's, never a hash-map pick.
- P2, fix forward: a run that carried several steered messages and answered none sends one line.

## Open Gaps

- P2: a run carrying several steered messages that answered none sends one honest line, not one per message.
- P3: the phone's composer passes no running items or latest work time to `providerWait` (`ThreadComposer.tsx`),
  so a stale silent card can contradict visible activity. Next: pass `itemRunning` and the newest work line's time as
  Web does.
- P3: a card's `latestAnswerExcerpt` (sidebar preview) can still read a placeholder an older host stored.
- P3: GOAT 1 also dropped a repeated identical `final_answer` in one turn. GOAT 2 still forwards it, because its live
  deltas would leave a stream that never completes. Not a no-response cause.
