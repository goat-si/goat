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
  gate's judgment of its `run.finished` line (new `run_end_held` in goat2-host-bot
  `watchdog/waiting.rs`, on goat2-host-core `completion_gate::busy_in_lines` and `awaits_results`,
  made public; the `host-core-src-lines` ratchet left no room for it in host-core: children in
  flight, an active goal, input it went straight on with, or a launch or dispatch of its own still
  owing a result, also on another machine), or its own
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
- C-gate fixes: `a_worker_that_waited_on_a_quick_child_and_went_on_is_no_silent_death` and
  `a_failed_run_is_still_a_silent_death_when_a_later_run_hands_work_on` written against round-1
  findings; `a_worker_waiting_on_a_launch_or_dispatch_it_awaits_is_no_silent_death` and
  `a_later_progress_report_never_hides_a_failed_run` FAILED against the round-2 watchdog files.

Green (observed fresh, Linux cc VM, Rust 1.95, `CARGO_INCREMENTAL=0`):

- `cargo test -p goat2-host-kit -p goat2-engine-acp -p goat2-host-ports -p goat2-host-bot
  -p goat2-host-scheduler -p goat2-host-ws -p goat2-host-slack -p goat2-host-mcp-dispatch` on
  `284a9bc1a0`: 55 test binaries, 3453 passed, 0 failed, 3 ignored.
- After the last code changes (clippy fixes in host-kit, `run_end_held` moved to host-bot):
  `cargo test -p goat2-host-kit` 309/309, `-p goat2-host-core --lib completion_gate` 7/7,
  `-p goat2-host-mcp-dispatch --lib bot::work_ledger_tests` 92/92, `-p goat2-host-bot` 345/345.
- `cargo clippy --all-targets -- -D warnings` on host-kit, engine-acp, host-core, host-ports,
  host-bot, host-mcp-dispatch: clean. `node scripts/check-ratchets.ts`: exit 0
  (`host-core-src-lines` 91491 / 91495). `scripts/check-layers.py`: ok. `git diff --check`: clean.
- `@goat2/client`: `pnpm test` 273 files / 2608 tests passed, `pnpm typecheck` clean, oxlint clean
  on the two changed files.

NOT RUN: `packages/client-runtime` Vitest (its runner requires Node 26.12.1; this VM has 22.24.0;
`ci:web` covers it). NOT RUN: `cargo test -p goat2-host` integration tests (`tests/bot_runtime.rs`
no-reply cases) and `cargo test --workspace`; `ci:rust-test` / `ci:rust-full` cover them. NOT RUN:
macOS post-merge host check (AGENTS.md "Host changes get a post-merge run on the other OS").

Review: Astra 6.3 C-gate round 1 (47553749) 0 P0 / 3 P1, round 2 (95e9c7c12a) 0 P0 / 2 P1. Every
finding was fixed with a test (`11a84af646` and after). The reviewer declined a third round under
the owner's review rule (AGENTS.md "Review rules", docs/lanes/PART1.md "Fast merge" item 4: at
most two rounds, the open item goes to the owner), so the round-2 fixes have no independent
verdict yet: owner disposition requested.

## Open Gaps

- A run end judged without a `run.finished` line (a synthetic idle card, as some tests drive it)
  uses current state (`thread_busy`) only.
- `crates/goat2-thread-store/src/find.rs` `is_bot_no_reply_placeholder` (Cmd+F projection mirror of
  `apps/web` `projectThread.ts`) still matches only exact `NO_REPLY` / `No response.`; owned with
  the web projection.


## 2026-12-18 (later): BOT-VERIFIER-ASTRA findings on PR #6384

Reported by the fleet hub (BOT-VERIFIER-ASTRA on head `6c695946`); fixed in a follow-up commit on
the same branch (no rebase).

- P1: a template tag after a marker line made the whole rest silent, hiding an answer after a
  closed block (`NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\n정상 답변입니다.`; broke
  `apps/web/src/bot-home/botReplySanitizer.test.ts`). Now a message is silent only when everything
  after the marker line is internal (envelopes through their closing tag, GOAT wakes, role lines).
  The stream hold no longer drops the rest early: it holds while the tail is internal (at most
  16 KiB) and releases all of it when other text comes.
- P1: `strip_leaked_turn_echo` erased `<USER_REQUEST> is the tag used for input.` and cut everything
  after an echo. An envelope is now a tag alone on its line, a whole `<tag>...</tag>` line, or a tag
  with its text right after it whose closing tag follows; a tag followed by a space and words is
  prose. Echoes are taken out and the text after them kept (it returns `Cow<str>`). The engine guard
  follows the same rule (text after a closed echo is kept, the role lines around it dropped).
- `silence.rs` inline tests moved to `silence_tests.rs` (945 lines).
- Catch-up judges only new run ends and reads the worker log once (`run_ends_held`, `RunEnd.finished_seq`).

Verification (observed, Linux cc VM): `cargo test -p goat2-host-kit -p goat2-engine-acp
-p goat2-host-bot -p goat2-host-ws -p goat2-host-slack -p goat2-host-scheduler` 49 binaries, 2434
passed, 0 failed; `-p goat2-host-mcp-dispatch --lib bot::work_ledger_tests` 92/92; clippy
`-D warnings` (host-kit, engine-acp, host-bot, host-mcp-dispatch) clean; `@goat2/client` 2607/2608
under cargo load (`utf8.test.ts` 8 MiB case; 3/3 when rerun alone), `botNotifyDedup.test.ts` with
72 + 109 shared vectors, typecheck clean; `apps/web` `src/bot-home` + `src/host` Vitest 1031/1031
(incl. `botReplySanitizer.test.ts` 9/9); check-ratchets exit 0; check-layers ok.


## 2026-12-18 (later still): BOT-VERIFIER-ASTRA stream leaks on PR #6384

Reported by the fleet hub on head `4fbecc2db2`; fixed in one more commit on the same branch.

- A GOAT wake after a space behind the tag (`<USER_REQUEST> [GOAT watchdog: ...]`) streamed out
  byte by byte: `envelope_line` / `envelopeLine` now read a tag followed by a space and a GOAT wake
  as internal, and a tag whose GOAT wake is still arriving (`<USER_REQUEST> [GO`) is held.
- An echo longer than 16 KiB was released: the tail bound is gone; an echo is held however long.
- Slack streamed the held echo before an answer: `stream_visible_start` (goat2-host-kit) gives
  where the answer starts after a placeholder line and an echo, and Slack's `flush` opens the
  stream there (the durable record counts the skipped echo as shown).
- WebSocket viewers keep the raw, offset-consistent text when an answer follows a held echo
  (`streams.rs` offsets are the item's UTF-16 positions, shared by live appends and replays); the
  web sanitizer now takes a leading placeholder line and the closed internal blocks after it out
  of a reply that goes on with an answer (`apps/web/src/bot-home/botReplySanitizer.ts`, authorized
  by the hub), and reads `<tag> [GOAT ...` as internal.
- The stream holds moved to `push/silence_stream.rs` (`silence.rs` 875 lines).

Red on `4fbecc2db2` (observed): `stream_hold_never_lets_an_echo_out` (hold emitted
`"NO_REPLY\n<USER_REQUEST> ["`), 2 shared vectors in Vitest (the >16 KiB echo, `<USER_REQUEST> [GO`),
the new web sanitizer test (whole text with the watchdog returned).
Green (observed): `cargo test -p goat2-host-kit -p goat2-engine-acp -p goat2-host-bot -p goat2-host-ws
-p goat2-host-slack -p goat2-host-scheduler` 49 binaries, 2436 passed, 0 failed (incl. the new Slack
test `a_leaked_turn_echo_never_reaches_a_slack_stream`); clippy `-D warnings` (host-kit, host-bot,
host-slack) clean; `@goat2/client` 2608/2608, typecheck clean; `botReplySanitizer.test.ts` 11/11;
`apps/web` `src/bot-home` + `src/host` + `src/timeline` 1600/1602 (the two failures,
`ProofTimelineCard` blob URL and `checkpointRollback.guards` timing, touch no changed file;
`ProofTimelineCard` fails alone too); oxlint clean; check-ratchets exit 0; check-layers ok.
NOT RUN: Slack test red on the old code; mobile tests; `cargo test --workspace`.

## 2026-12-18 (last): BOT-VERIFIER-ASTRA Web display findings on PR #6384

Reported by the fleet hub on head `c261c233a8`; fixed in one more commit on the same branch.

- A fenced `NO_REPLY` before a watchdog block and an answer, an answer on the line of a multi-line
  `</USER_REQUEST>`, and `<remote_reports>` before an answer showed internal text in Web (or lost
  the answer). `@goat2/client` now has `stripLeadingNoReplyEcho` / `botNoReplyEchoAnswerStart`,
  the TypeScript twin of `stream_visible_start` (the same `firstUnitAndRest` and
  `classifyTurnEchoAt` grammar), and `apps/web/src/bot-home/botReplySanitizer.ts` cuts with it
  before its trailing-envelope pass; the v3 ad-hoc `answerAfterLeadingSilentBlocks` is gone.
- `botNotifyDedup.parity.json` gained `answerAfterEcho` (21 vectors: text, text from where the
  answer starts), run by `shared_rust_ts_parity_vectors` (Rust) and `botNotifyDedup.test.ts`.
- `apps/mobile/` untouched.

Red on `c261c233a8` sources with the new tests (observed): `botReplySanitizer.test.ts` 3 failed /
11 passed (the three cases); `botNotifyDedup.test.ts` 7 failed (helper missing).
Green (observed): `cargo test -p goat2-host-kit -p goat2-engine-acp -p goat2-host-bot -p goat2-host-ws
-p goat2-host-slack -p goat2-host-scheduler` 49 binaries, 2436 passed, 0 failed; `@goat2/client`
2616/2616 (273 files), typecheck clean; `botReplySanitizer.test.ts` 14/14; `apps/web`
`src/bot-home` + `src/host` + `src/timeline` 1604/1605 (`ProofTimelineCard` blob URL, unrelated,
fails alone on v3 too); web typecheck clean; oxlint clean; check-ratchets exit 0.
NOT RUN: mobile tests; `cargo test --workspace`; a rendered-UI screenshot (hub captures it).

## 2026-12-18 (v5): one-line envelope before an answer (#6384 v4 re-audit)

Reported by the fleet hub on head `7cc8980773`.

- `NO_REPLY\n<remote_reports>x</remote_reports> answer` showed the tag in Web and Slack, and
  `NO_REPLY\nuser\n<USER_REQUEST>x</USER_REQUEST> answer` lost the answer in Web. After a no-reply
  marker, a whole envelope with text after it on its line is now internal up to that text
  (`whole_envelope_tail` in `silence.rs`, `wholeEnvelopeTail` in `botNotifyDedup.ts`), and the
  answer after a closing tag starts past its spaces (also after a multi-line close). Without a
  marker before it, such a line stays prose (`strip_leaked_turn_echo` and `envelope_line` are
  unchanged). Web and Slack both cut through the shared helper, so neither needed its own change.
- `answerAfterEcho` vectors 21 to 27 (two expectations lose their leading space), plus two
  `placeholder` and two `holdPrefix` vectors.

Red on `7cc8980773` sources with the new tests (observed): `botNotifyDedup.test.ts` 7 failed,
`botReplySanitizer.test.ts` 2 failed, host-kit `shared_rust_ts_parity_vectors` and
`stream_hold_never_lets_an_echo_out` failed.
Green (observed): `cargo test -p goat2-host-kit -p goat2-engine-acp -p goat2-host-bot -p goat2-host-ws
-p goat2-host-slack -p goat2-host-scheduler` 49 binaries, 2436 passed, 0 failed; clippy
`-p goat2-host-kit --tests -D warnings` clean; `@goat2/client` 2620/2620, typecheck clean;
`botReplySanitizer.test.ts` 16/16; `apps/web` `src/bot-home` + `src/host` + `src/timeline` with
cargo running alongside had 9 failures, 8 of them UI component tests (`BotChatTabs`,
`BotChromeChips`, `BotWelcomeModel`) that pass when rerun alone; `ProofTimelineCard` (blob URL,
unrelated) still fails; web typecheck clean; oxlint clean; check-ratchets exit 0.
NOT RUN: mobile tests; `cargo test --workspace`; a rendered-UI screenshot.
