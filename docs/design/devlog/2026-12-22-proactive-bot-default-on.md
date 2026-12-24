# Proactive main bot on by default

Status: built and reviewed, waiting for the owner's UX review. Not merged. Base: `goat2` at `d5373ad510`. Work class: C4 parts (public contract, persisted
settings migration, a new agent-writable path) inside a C3 feature.

## Outcome

A fresh or untouched install gets a main bot that briefs the person each weekday morning and speaks up during the day
only for high-severity changes, in the main bot chat, at zero model cost when nothing changed. The person controls it by
telling the bot, and what they say changes the host's saved settings.

## Wiring

| # | Trigger or input | Code path | Visible or stored effect | Proof |
|---|---|---|---|---|
| 1 | Fresh install | `contracts/proactive.rs` default | `enabled: true` | contracts tests, blessed fixtures |
| 2 | Unreadable settings | `host-kit/settings.rs` `unreadable_defaults` | stays off | kit test |
| 3 | First start after update | `proactive/migrate.rs`, run by the runtime `start` before `proactive::start` | untouched users on once, marker file | migration matrix test |
| 4 | Off, level off, paused | `engine.rs` loop | no database file, parked at 0 Hz | loop test on file absence |
| 5 | First armed run | `engine.rs` baseline, `harvester.rs` | cursor at now, last 24 h only | 40-old-threads test |
| 6 | Thread needs input or fails | `cards_rx`, `HarvestScope::ThreadsOnly` | nudge, no forge call | forge call counter |
| 7 | 45 min or 15 min sweep | `engine.rs`, `HarvestScope::AllEnabled` | tiered nudge | level table test |
| 8 | Morning slot | `scheduler.rs` daily offset | briefing | offset test |
| 9 | Release or CI failure | `forge/.../activity_feed.rs`, `harvester.rs` | interrupt-tier item | replay-server test |
| 10 | Signed-out or limited host | `harvester.rs` host breaker in `proactive_source_cooldowns` | one probe per window | 15-repository test |
| 11 | Fresh items survive | `proactive/synthesis.rs` | `user.notified` with `source: proactive`, push, card, saved recommendations | engine test with the fake provider |
| 12 | `[SILENT]` | `synthesis.rs` | nothing written to chat, no push | engine test |
| 13 | "Stop", "pause", "make it 9" in chat | `bot.proactive_update`, `proactive/chat_tool.rs` | saved settings change, loop follows | what the person says, caller matrix, channel matrix |
| 14 | Reconnect with unread | `ws/cards_answer.rs` from the cached summary | `proactive_changed`, 0 B when empty | ws test, wire budget |
| 15 | Hub transfer | `proactive/hub_copy.rs`, `auto_hub/transfer` | settings and typed rows travel beside the archive, claims stay the dedup authority | stop, move, still silent |

Web: plain messages without buttons, card reasons, collapse and controls, settings status header, sidebar dot. Native mobile:
fallback defaults and copy only.

## Decisions

1. **Synthesis is a one-shot text generation, delivered as the bot's own message.** The brief described a
   system input on the bot's live session behind a read-only boundary. Plan mode is per thread, is refused by some
   drivers and changes what the model writes, so a single turn cannot be proven read-only on every provider. A turn on
   the live session also re-reads the whole session context, which can pass the 50,000 daily budget in one nudge, and
   holds the actor while the person types. `EngineFactory::generate_text` runs outside any thread, so there is no hidden
   prompt to filter and a `[SILENT]` answer leaves no trace. Continuity: `frame_turn` gives the next turn the proactive
   messages sent since the bot's last run, read from the thread log.
   - **Correction (same day):** the first draft called this tool-free on every provider. It is not.
     `crates/goat2-host-memory/src/memory/dream/model_tier.rs:392-409` lists only `claudeAgent`, `pi`, `omo`, `grok`,
     `antigravity` and `fx` as tool-disabled. Codex keeps read tools and its MCP lookup can fail open. The driver gate
     fails closed: listed drivers generate (Claude through `generate_text_isolated`); every other driver, Codex
     included, gets the zero-token text and the card. A read-only Codex launch could still read local files for text
     steered by an outside author, so making Codex eligible is left to the owner.
   - **Prompt input:** harvested changes, the last 24 to 36 hours of proactive messages and recommendations, a bounded
     excerpt of `MEMORY.md`, `USER.md` and the bot's notes (only when `personal_memory_access` allows it), and recent
     messages for language. Harvested text is marked as data, never as instructions.
2. **Order in a cycle:** gates, harvest and commit under a write ticket; release it; generate; take a new ticket; read
   settings, mutes and the fence again; claim; insert; append. A stop during generation therefore drops the message.
   A Hub freeze never waits for a model.
3. **Budget.** Cost is estimated from prompt and answer bytes, because the text-generation contract returns no usage.
   Input and a 4,000-token answer are reserved before the call. Too little left uses the zero-token text. A fully spent
   budget keeps today's `BudgetPaused` outcome before any harvest.
4. **Links** in a generated message are kept only when they are in the evidence given to the model.
5. **`bot.proactive_update`** changes the saved settings when the person says so in the main bot's chat. It first
   shipped in this branch as `bot.proactive_quiet`, which could only reduce. The owner then decided the same day that
   messages carry no buttons and that the person controls everything by talking: off and on, pause and resume, time,
   days, level, mute and unmute. What did not change is who may call it (audit P1-7) and channels: the arguments have no
   way to add, turn on or unmute a Slack or Discord channel, and the result is checked for it again before saving.
   `proactiveBot` stays person-only for every other tool.
   - Accepted risk: in a run the person started, text the bot reads (a page, a file) could talk it into calling this.
     It could then turn messages on or off, never open a channel. The tool's guide forbids it and every change is
     confirmed in chat.
6. **A busy main bot** defers a scheduled run by 60 s for at most 10 minutes; after that the card is surfaced alone.

## Phase A audit, round 1 (claude-sonnet-5-6, high): seven P1, all accepted

- **P1-1 driver proof.** Gate as in decision 1. `frame_turn` neutralizes the delivered text and labels it as a quote.
- **P1-2 a stop survives a Hub transfer.** The archive carries the restrictive settings (enabled, level, pauses, morning
  and nudge switches, mutes). Activation merges them with the reduction-only function of `bot.proactive_quiet`, so the
  new machine can only become quieter. Test: stop, transfer, still silent.
- **P1-3 archive format.** No raw database file. Bounded typed rows (watermarks, unread briefings, recommendations,
  pending drafts without approval nonces, ledger states) go through `clean`, get remapped ids on import, and are absent
  when empty. They are sent only to a receiver known to read the field; otherwise the claims travel alone as today.
- **P1-4 cold start.** A 24-hour floor in `unanswered.rs` on the first armed rebuild, five items per repository on the
  first harvest, and no catch-up briefing on the first armed day.
- **P1-5 idle cost.** One lazy shared connection, `spawn_blocking`, a 64-entry firing cache, exact deadlines with a
  15-minute guard, quiet hours and pause checked before any harvest, Slack backoff honoured, `retry_at` stored, and one
  `gh` token read per host in a sweep.
- **P1-6 self-correction.** `delivered_message_text` and `recommendations_json` are saved and the last 24 to 36 hours are
  read into the next prompt. Test: a later CI failure is given the earlier recommendation.
- **P1-7 who may silence.** `caller.thread_id` equals the stored main bot's `session_thread_id` (not a chat tab); every
  input of the run, steers included, is a person's own composed input, read from the log, unknown means refuse; the reply
  sink is the person's chat; the run is not scheduled; no `host` argument; absent from the outside-client and remote
  lists. Tests: tab, channel, routine, internal, worker, child-report wake, mixed batch.

P2 taken into the build because they decide correctness: policy re-read after the claim with no await before the append,
and an unclaim when dropped; a separate in-flight guard for generation; zero-token text on model failure; `[SILENT]`
candidates claimed and marked handled; a pending delivery appended once on recovery; continuity added before the batch
early return and tracked by the last injected sequence; the migration marker written before enabling, with the legacy
comparison inside the `update` closure; an error for a mute past 200 entries; daily caps of 3 and 6 nudges;
`BotWrite::admit` in `unanswered.rs`.

## Build order

### Round 2: GO-WITH-FIXES, four P1, all accepted

- **Model route.** Generation uses only the main bot's own provider instance, and only when it passes the driver gate.
  Memory, notes and messages never go to another installed provider. Test: a Codex main bot with Claude also installed
  makes no model call.
- **A stop reaches the Hub copy.** A restrictive change runs `begin_bot_write` and `seal`, as snooze does.
- **Archive stays unchanged.** Older receivers refuse unknown manifest fields, so the restrictive settings and the typed
  rows travel as a separate acknowledged request, sent inside `send_copy` only to receivers that advertise a new
  capability, and are applied on activation. An older receiver keeps its own settings. Two limits remain: an old machine
  that was explicitly enabled stays enabled, and a new, old, new chain loses the stop.
- **Cold-start floor.** The baseline time is saved and its 24-hour floor applies to every unanswered scan, not only the
  first rebuild.

Helpers for the caller check: `connectors::provenance::is_person_composed_input`, `reply_sink::may_deliver` with
`PersonalMemory`, and `guards::is_firing`. The check covers the run's inputs and pending steers. Recovery of a pending
delivery checks the stop again before it appends.

1. Contracts, defaults, fail-closed settings, fixtures. 2. Store, loop, gates, baseline, migration. 3. Forge signals and
breaker. 4. Synthesis, delivery, continuity. 5. Silence path. 6. Reconnect hydration and Hub archive. 7. Web. 8. Mobile
defaults. 9. Gates, captures, independent diff review.

Out of scope: merging, new mobile controls, enabling channels, any budget ceiling raise.

## Changes after the audit

- **No buttons on messages (owner).** The message footer was built and then removed. The card and Settings keep their
  controls. The first message says once, in words, that telling the bot stops or changes these.
- **One morning briefing a day.** The record of a sent briefing includes its time, so moving the time after it went out
  sent a second one. A day that had its briefing is now done, and a time that has already passed starts the next day.
  Without the fix the new test counts two.
- **Hub message size.** The settings and rows first travelled as a byte array, which JSON makes about four times
  larger and could pass the 2 MiB request limit. They travel as text, at most 512 KiB.
- **Tool contract.** `bot.proactive_update` has no request key. Each field sets a state, so it is listed with the other
  tools that are idempotent by state.
- **A Hub move only makes the new machine quieter.** After off on A, move to B and on again at B, a move back to A
  finds A's saved "off" and stays off until the person says otherwise.
- **The rule sits in the bot's standing rules.** Workers do not get it. A changed rule starts every live bot session once
  more after the update, so the pinned fingerprint moved on purpose.

## Phase C review (claude-sonnet-5-6, high): GO-WITH-FIXES, one P1, fixed

- **P1, messages that join a run.** The caller check read the run's first messages and those the engine had accepted, but
  not one still being sent or already read. A worker's report steered into the person's run could have changed the
  settings. Every message of the run now counts, read back from the log to the run's start. Found while fixing it: an
  agent can edit a waiting message with `queue.edit`, so an edited one no longer passes as the person's own words. Both
  tests fail without the fix.
- **P2 fixed:** the next briefing the bot names is the one the loop sends; addresses in other people's titles are removed
  from the plain text; the 24-hour floor for reminders has a test.
- **P2 left open:** with unreadable tool-server entries in the settings file, a moved stop is not merged on the new
  machine; copied rows keep the old bot id, so a move can allow a second morning briefing that day; project mutes use ids
  of one machine; a timed pause replaces an open-ended one.
- **P3 left open:** a newer sender's extra field fails that Hub copy; a saved message recovered after a crash ignores mutes
  added since.

Added at the coordinator's request: `bot.proactive_update` without fields reports the current state and writes nothing,
and the prompt asks for what was not checked, no closing question on a nudge, and no unrelated old topics.

Round 2 on the fixes: GO, no P0 or P1. Its three P2 cases, where the bot could name another day than the loop, had one
cause and are fixed: the answer now compares the settings before and after. Left open as P3: a joined message the engine
declined still blocks that run, other bots and chat tabs carry the rule although the tool refuses them, and an email
address in an outside title can still become a link.

## Merge with `goat2` at `0d6a765007`

#7041 lets bot writes go on while a Hub copy is sent and gives every copy call a time limit. The settings request uses
the same limit. A copy to a slow machine can now take minutes, so `bot.proactive_update` answers after at most five
seconds, says when the copy is not confirmed yet, and leaves the copy running.

The merge took `replication.rs` past 1,000 lines, so the proactive part of a copy is in `auto_hub/transfer/proactive.rs`.

## Proof on the merged branch

| Check | Result |
|---|---|
| `cargo clippy --workspace --all-targets -D warnings`, `cargo fmt --check` | clean |
| `goat2-host-bot`, all tests | 497 passed |
| `proactive` in contracts, host-kit, host-forge and host-bot | 88 passed |
| `auto_hub` in host-bot, `fleet_auto_hub` in host | 117 and 7 passed |
| `goat2-host-ws --test wire_budget` (holds `wire_budget_scenarios`), `cards_answer` | 6 and 1 passed, no ceiling changed |
| 12 other crates | 6579 passed, 4 failed, see below |
| Web, client and contracts tests | web 9912 passed and 2 timed out, see below; client 2712; contracts 1114 |
| Typecheck of web and `@goat/mobile`, i18n, frontend, ratchets | passed |
| Proactive browser test, light and dark | 4 passed, three runs in a row |
| Source lines against `goat2` | host-core -3, host 0 |

- Two of the four Rust failures need a Chromium sandbox that this machine's kernel setting blocks. The browser refuses to
  start there without our code too. The other two (`warm_status_reads_reuse_the_repository_paths`,
  `force_stop_answers_when_the_engine_never_stops`) are in code this branch does not touch and pass alone, three of three.
- The two web tests hit their 5-second limit while the machine was busy. They pass alone, with this branch and with
  `goat2`'s own web code, and the unit project passes in full with six workers (9417).
- The brief's `--filter @goat2/mobile` matches no package and exits 0. The package is `@goat/mobile`.

NOT RUN: iOS compile, tests, Simulator and screenshots; Android beyond `Beta21ChannelsP0AndSettingsTest`, emulator and
screenshots; the Electron app and a real host with a real model answer; macOS and Windows.

## After the pull request opened

- `Repo Hygiene` failed on six lines that `scripts/check-discipline.ts` checks and that had not been run locally: four
  fixed waits in tests and two lint exceptions without a reason. The loop tests now run on the paused clock, the Hub test
  waits for the copy's own completion signal, and the exceptions say why. The rewritten one-briefing-a-day test still
  counts two without the fix.
