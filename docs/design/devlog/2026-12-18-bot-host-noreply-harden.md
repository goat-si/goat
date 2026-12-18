# Bot host NO_REPLY hardening and SILENT_DEATH false positives

## Goal

A bot chat never shows (or the host never delivers or persists as the bot's reply) a no-reply
marker, wrapped or not, nor a turn the agent echoed after it. Live bug report 2026-12-18: an
assistant bubble showed `NO_REPLY` followed by `user`, `<USER_REQUEST>`, a
`[GOAT watchdog: SILENT_DEATH] ...` wake and `<ADDITIONAL_METADATA>`. Second goal: the bot work
watchdog stops waking a bot with `SILENT_DEATH` for a worker run that ended on purpose to wait.

Lane: Bot-Host-NoReply-Harden (GOAT 2 Bot Gap Closure Sprint, reporting to Bot-Sprint-Fleet-Hub).
Branch `fix/bot-host-noreply-harden`, base `origin/goat2` `0b6eab397a`, later merged with
`origin/goat2` `63f13bd116` (brings PR #6341). `$cxc-loop` is not installed on this Linux VM: the
P -> A -> B -> C -> D discipline was run by hand (this entry is its record).

## Baseline & Audit Evidence

P table (inferred from reading code at `0b6eab397a`, confirmed by the red runs below):

| Layer | Where | Finding |
|---|---|---|
| engine-acp | `crates/goat2-engine-acp/src/items/projector/updates.rs` (`agent_message_chunk` arm), `projector/mod.rs` `append_segment` | Every `agent_message_chunk` text is appended to the open assistant segment. `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` are Antigravity's own prompt template: GOAT never writes them (repository search). The model wrote `NO_REPLY` and then its template of the next prompt in the same generation, and agy streamed it as assistant text, so the item (live deltas and the completed, persisted item) carried it. `consumes_echoed_prompt` only drops `user_message*` updates equal to the sent prompt. |
| host-core / watchdog | `crates/goat2-host-core/src/mcp/completion_gate.rs` (module doc, `thread_busy`), `crates/goat2-host-bot/src/bot/watchdog.rs` `report_seen`, `crates/goat2-host-ports/src/bot/watchdog.rs` `scan` | A launched worker that ends a completed run while its children, launches or goal are in flight gets no completion wake for that run (the gate holds it and later sends only the newest run's). The watchdog waits for a report of each run, so it raised SILENT_DEATH two minutes after every such run. A `progress` / `needs_input` `origin.report` was not considered. |
| host-bot / host-kit suppression | `crates/goat2-host-kit/src/push/silence.rs` `is_no_reply_placeholder`, stream hold; `crates/goat2-host-bot/src/bot/guards.rs` `answer_text` | Only a whole-text marker or phrase matched: `NO_REPLY` followed by anything, backtick-wrapped or quoted markers went out as the reply; the live stream hold released at the first non-marker byte. |
| client twin | `packages/goat2-client/src/botNotifyDedup.ts` | Same grammar gap (PR #6341 later added code-wrapped markers only). |

Delegated analysis (task.create): Grok 4.7 (high) traced the engine-acp path; Kimi 3.1 (high)
traced the watchdog path and named the existing tests whose per-run semantics must stay.

## Decisions

- Engine root cause fix: `items/echo_guard.rs` per assistant segment. It drops from an exact role
  line (`user`, `human`, `model`, `assistant`) whose next non-empty line opens a user-turn
  template tag (`user_request`, `additional_metadata`, `user_query`, `user_input`,
  `user_message`) to the end of the segment, outside code fences (CommonMark char and length).
  Only a possible line start is held back; held text is flushed at the segment's close, so nothing
  is lost. Not taken: "close the reply on the next chunk after the prompt response" (Grok's
  suggestion), because agy sends late chunks of the same reply after `end_turn`.
- One no-reply grammar on both sides, proven by one vector file
  (`packages/goat2-client/src/botNotifyDedup.parity.json`, run by cargo and Vitest): wrapped
  markers (inline code, a fenced block that is the whole text, quotes, emphasis, closing
  punctuation), and a placeholder line followed by a leaked turn echo (a template tag or a
  `[GOAT ` wake, directly or after a role line; a role line alone is not enough). The stream hold
  keeps a backtick, fence or quote opening and a "marker line + possible echo" prefix.
  `strip_leaked_turn_echo` (role line + tag/wake, or Antigravity's envelope opening a line) cuts an
  echo off a real answer at delivery only (`guards::answer_text`, `silent_recap`): the client runs
  its check on every streamed delta, so it must stay bounded.
- Watchdog: `WorkEntry.waiting_until_ms` (serde default, skipped when None: old ledgers read
  unchanged). Evidence is always the run's own and only for a completed run: the completion
  gate's judgment of its `run.finished` line (new `completion_gate::run_end_held` in
  goat2-host-core: children in flight, an active goal, input it went straight on with, or a launch
  or dispatch of its own still owing a result, also on another machine), or its own
  `progress` / `needs_input` report (tied by the run id in its `local-report:<corr>:run:<run>:`
  key, by time for older keys; the stall window from it). A tick only extends an existing mark
  while `completion_gate::thread_busy`; nothing found later marks a run. A marked run is
  superseded once the worker runs again (continuation, a later run start in a catch-up, or a
  later run entry by start time). Unmarked runs keep their own watch (the per-run tests named by
  the Kimi slice still pass, and a failed run stays a silent death).
- C-gate (Astra 6.3, high, default tier): round 1 0 P0 / 3 P1, round 2 0 P0 / 2 P1; each finding
  fixed with a test (`work_ledger_tests/reactive_wait.rs`, the shared vectors, the engine and
  host-kit edge cases).
- Scope: the fleet hub expanded the lane to `packages/goat2-client/src/botNotifyDedup.ts` and its
  tests after PR #6341 landed. `apps/web` and `apps/mobile` untouched.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/bot-host-noreply-harden` | Bot-Host-NoReply-Harden | engine-acp, host-kit, host-bot, host-ports, host-mcp-dispatch tests, @goat2/client parity | see the bundle report (2026-12-18) |

## Verification Proofs

Red on the base, observed by running the new tests against the unmodified code:

- `cargo test -p goat2-host-kit --lib push::silence` with base `silence.rs`: 5 of 6 new echo tests FAILED.
- `cargo test -p goat2-engine-acp --lib items::` with base projector: `an_echoed_prompt_template_turn_never_reaches_the_assistant_item` FAILED (streamed text contained `USER_REQUEST`).
- `cargo test -p goat2-host-mcp-dispatch --lib reactive_wait` with base watchdog: both host tests FAILED (`SilentDeath { ended_at_ms: T0+1min }` three minutes in).
- Vitest `src/botNotifyDedup.test.ts` with base TS (after the merge): 3 new tests FAILED.

Green (fresh, on the branch): recorded in the PR description and the bundle report.

## Open Gaps

- A run end judged without a `run.finished` line (a synthetic idle card, as some tests drive it)
  uses current state (`thread_busy`) only.
- `crates/goat2-thread-store/src/find.rs` `is_bot_no_reply_placeholder` (Cmd+F projection mirror of
  `apps/web` `projectThread.ts`) still matches only exact `NO_REPLY` / `No response.`; owned with
  the web projection.
