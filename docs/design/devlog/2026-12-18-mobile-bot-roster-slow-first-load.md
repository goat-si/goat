# Mobile Bots tab: slow first roster load, early failures (2026-12-18)

Owner report: on the phone's first screen the bot roster loads slowly, the connection seems to drop
first, about three waits are needed, and a failure shows while it is still loading.

Base: `origin/goat2` at `0a993eb21b`. Class C2 (mobile hook and screen plus one client-runtime
read budget; no wire schema, host or persisted-state change).

## Root cause (inferred from code)

The cause below comes from reading the code. Its 3 s, 2 s and manual-retry sequence matches the
report, but the cold catch-up time on the owner's phone was not measured. A cold first load reads the
roster while the paired computer's cards may still be arriving over a Pen relay. Three fixed short
deadlines meet that slow but healthy load:

1. `listBots` (`packages/client-runtime/src/goat2/botMethods.ts`) waits at most
   `DEFAULT_BOTS_SNAPSHOT_WAIT_MS` (3 s) for the bots snapshot, then fails with `rosterProblem:
   "timeout"`. A socket closed or replaced mid-read (resume, relay-to-direct path change) fails it
   with `"unreachable"`. The shell subscription keeps catching up in the background meanwhile.
2. `useMobileBotRoster` showed that failure as soon as the read was not pending, retried once
   after 2 s, and then showed it again. The person's manual Try again was the third read, the one
   that could find the caught-up snapshot: "한 세번 기다려야".
3. `BotsTabScreen`'s `useRosterDeadline` turned any empty waiting roster into "Bots did not answer
   in time." after 3 s, including while a machine was still connecting or a read was under way.

The host is not involved: remote `list_bots` forwarding waits up to 60 s
(`crates/goat2-host-ws/src/ws/remote_settings.rs` `REMOTE_REFRESH_TIMEOUT`). The connection itself
has longer bounds: the native Pen dial allows 120 s (`apps/mobile/src/connection/penSocket.ts`) and the
supervisor gives one setup attempt 15 to 45 s (`SETUP_TIMEOUT_FLOOR_MS`, `SETUP_TIMEOUT_CAP_MS` in
`packages/client-runtime/src/connection/supervisor.ts`).

## Decisions

- The roster read gets a platform budget: `setGoat2BotRosterListWaitMs` changes only the registered
  `listBots` method. Commands, sends and owner checks (`verifiedBotChatOwner`) keep 3 s, and web,
  desktop and the existing runtime timing tests keep the 3 s default. Mobile sets 15 s at startup,
  five times the default and inside one connection setup attempt. It follows the existing
  `setDefaultGoat2ShellCursorPersistence` startup setter pattern. A shell that takes over a one-shot
  read leaves it only the rest of the same budget (it used to start a second full window).
- A failed read gets two automatic retries (after 2 s and 4 s: three reads in all), counted in the
  atom registry per query and Home selection, so every mounted reader shares them. The count resets
  when the app leaves the foreground, the computer disconnects or a read settles. A Home session
  replaced without any of those keeps a spent count, and its failure stays visible with Try again.
  While a retry is still ahead the roster reports `loadingBots` and no `error`. An incomplete answer
  keeps its one immediate recheck. Refusals and stale or unrelated owner answers are never retried, as
  before.
- The Bots tab's empty-screen deadline pauses while a read or its retry is ahead (the hook bounds
  those and reports their failure). A machine still connecting lengthens it from 3 s to 45 s, one
  full setup attempt: the selected Home, any machine in view before a Home is chosen, or any candidate
  Home machine (`machinesConnecting`, from every paired environment, since a cold launch dials only
  the stored entry machine). Apart from a read, the empty wait never outlasts 45 s from when it began,
  however often connecting starts and stops. While the roster retries by itself, no Try again button
  blinks in and out. The 8 s recovery action stays.

## Wiring

| Layer | Piece | Before | After |
|---|---|---|---|
| Host | remote `list_bots` forwarding | 60 s reply timeout | unchanged |
| Runtime | `listGoat2Bots` direct callers (sends, owner checks) | 3 s | unchanged |
| Runtime | registered `listBots` method | 3 s | `goat2BotRosterListWaitMs()` (default 3 s) |
| Runtime | `setGoat2BotRosterListWaitMs` | none | exported from `@goat2/client-runtime/connection` |
| Runtime | shell takeover during a one-shot read | a second full window | the rest of the same budget |
| Mobile runtime | `apps/mobile/src/connection/runtime.ts` | none | sets `MOBILE_BOT_ROSTER_WAIT_MS` = 15 s |
| Hook | automatic retry of a failed read | once, after 2 s | after 2 s and 4 s |
| Hook | retry count | per mounted reader | one per query and Home selection, shared by every reader |
| Hook | automatic recheck of an incomplete answer | once, at once | unchanged |
| Hook | `error` while a retry is ahead | shown | null |
| Hook | `loadingBots` | none | read pending or retry ahead |
| Hook | refusal, stale or unrelated owner | no retry | unchanged |
| Screen | empty-screen deadline during a read or retry | 3 s | paused |
| Screen | empty-screen deadline while any candidate machine connects | 3 s | 45 s, and 45 s overall from the start |
| Screen | Try again | shown while retrying | hidden while `loadingBots`, shown with the final failure |

## Verification

Fail-first, each run against `origin/goat2` sources for the changed production files:

- `packages/client-runtime/src/goat2/botMethods.rosterBudget.test.ts`: "a platform roster budget
  lets the first read wait out a slow catch-up, and still bounds it" (the read had already failed at
  8 s without the method wiring) and "a shell that takes over a one-shot read late leaves it only the
  rest of the same budget" (still pending past 15 s with the second full window).
- `apps/mobile/src/connection/runtime.test.ts` "gives every bot roster read the phone's longer
  budget at startup": `expected 3000 to be 15000` without the startup call.
- `apps/mobile/src/features/goat-bot/useMobileBotRoster.test.tsx`: the new and revised retry tests
  failed on the base hook (`expected 'Bots did not answer in time.' to be null`, roster not pending
  while a retry was ahead). The timeout and unreachable cases now drive the third read pending, then
  answering.
- `apps/mobile/src/features/goat-bot/useMobileBotRoster.perf.test.tsx` "shows mapped live cards on
  cold open and on timeout…" drives two mounted readers on one real query through three failed reads:
  kept rows stay, no error until the last read fails, then no further read. The per-reader count of the
  first round failed it (a reader still had a retry left).
- `apps/mobile/src/features/workspace/BotsTabScreen.test.tsx`: four new tests failed on the base
  screen. The reconnecting-Home and unchosen-Home cases also failed on the first round of this fix
  (skeleton still shown at 45 s, failure at 3 s). The entry-machine-outside-the-view and flapping
  connection cases failed on the second round (failure at 3 s, no failure after 48 s).
- `useMobileBotRoster.test.tsx` "reports a candidate Home machine that is still connecting…" and
  "gives a new Home selection on the same query a fresh retry budget, shared by its readers" failed on
  the second round's hook.

Revised existing expectations, by design of this fix: `useMobileBotRoster.test.tsx` "retries a
failed Hub roster within its budget per owner…" (was once per owner) and "shows an honest roster
failure… once its retries are spent" (was at once), and the perf test above (was a failure at once).
The hook test's list mock now returns one query per input, as the real query family does.

Review: Codex `gpt-6.3-astra` high, default tier.

- Round 1 on `3dbad50fb9` asked for changes (2 P1, 2 P2, 1 P3): an unbounded skeleton while a
  supervisor keeps reconnecting, the 3 s failure with no selected Home, a second full window on shell
  takeover, thin retry coverage and overstated timeout citations. Fixed in `428cb2218a` and
  `b435f9a9e4`.
- Round 2 on `bb6abc9533` confirmed those and found 1 P1 and 2 P2: a cold launch dialing only the
  stored entry machine, outside the workspace scope, still failed at 3 s; flapping connection states
  restarted the deadline without an overall bound; and a same-query Home change inherited a spent
  retry count. Fixed in `e5a9f4c4cf`, with the tests above.

NOT RUN: a third review round. `AGENTS.md` allows at most two local review rounds, so the round-2
fixes are proven by their fail-first tests and the gates, not by a reviewer.

Gate results are in the PR description.

NOT RUN: on-device or Simulator reproduction over a real Pen relay. The coordinator owns the Release
Hermes Simulator boot and screenshot evidence.
