# Mobile Bots tab: slow first roster load, early failures (2026-12-18)

Owner report: on the phone's first screen the bot roster loads slowly, the connection seems to drop
first, about three waits are needed, and a failure shows while it is still loading.

Base: `origin/goat2` at `0a993eb21b`. Class C2 (mobile hook and screen plus one client-runtime
read budget; no wire schema, host or persisted-state change).

## Root cause

A cold first load reads the roster while the paired computer's cards are still catching up over a
Pen relay. Three fixed short deadlines met that slow, healthy load:

1. `listBots` (`packages/client-runtime/src/goat2/botMethods.ts`) waits at most
   `DEFAULT_BOTS_SNAPSHOT_WAIT_MS` (3 s) for the bots snapshot, then fails with `rosterProblem:
   "timeout"`. A socket closed or replaced mid-read (resume, relay-to-direct path change) fails it
   with `"unreachable"`. The shell subscription keeps catching up in the background meanwhile.
2. `useMobileBotRoster` showed that failure as soon as the read was not pending, retried once
   after 2 s, and then showed it again. The person's manual Try again was the third read, the one
   that finally found the caught-up snapshot: "한 세번 기다려야".
3. `BotsTabScreen`'s `useRosterDeadline` turned any empty waiting roster into "Bots did not answer
   in time." after 3 s, including while the computer was still connecting or a read was under way.

The host is not involved: remote `list_bots` forwarding waits up to 60 s
(`crates/goat2-host-ws/src/ws/remote_settings.rs` `REMOTE_REFRESH_TIMEOUT`), and the socket open
timeout is 15 s (`packages/client-runtime/src/rpc/session.ts`).

## Decisions

- The roster read gets a platform budget: `setGoat2BotRosterListWaitMs` changes only the registered
  `listBots` method. Commands, sends and owner checks (`verifiedBotChatOwner`) keep 3 s, and web,
  desktop and the existing runtime timing tests keep the 3 s default. Mobile sets 15 s at startup,
  the same bound as the socket open timeout. It follows the existing
  `setDefaultGoat2ShellCursorPersistence` startup setter pattern.
- A failed read gets two automatic retries (after 2 s and 4 s: three attempts in all). While one is
  still ahead the roster reports `loadingBots` and no `error`. An incomplete answer keeps its one
  immediate recheck. Refusals and stale or unrelated owner answers are never retried, as before.
- The Bots tab's 3 s deadline counts only while nothing is in progress (no read, retry or
  connection). It still ends an empty screen whose owner discovery never settles. While the roster
  retries by itself, no Try again button blinks in and out. The 8 s recovery action stays.

## Wiring

| Layer | Piece | Before | After |
|---|---|---|---|
| Host | remote `list_bots` forwarding | 60 s reply timeout | unchanged |
| Host | phone roster proof read | no extra deadline | unchanged |
| Runtime | `listGoat2Bots` direct callers | 3 s | unchanged |
| Runtime | registered `listBots` method | 3 s | `goat2BotRosterListWaitMs()` (default 3 s) |
| Runtime | `setGoat2BotRosterListWaitMs` | none | exported from `@goat2/client-runtime/connection` |
| Runtime | shell catch-up wait, one-shot bootstrap, remote read | 3 s each | same budget as the read |
| Mobile runtime | `apps/mobile/src/connection/runtime.ts` | none | sets `MOBILE_BOT_ROSTER_WAIT_MS` = 15 s |
| Hook | automatic retry of a failed read | once, after 2 s | after 2 s and 4 s |
| Hook | automatic recheck of an incomplete answer | once, at once | unchanged |
| Hook | `error` while a retry is ahead | shown | null |
| Hook | `loadingBots` | none | read pending or retry ahead |
| Hook | refusal, stale or unrelated owner | no retry | unchanged |
| Screen | `useRosterDeadline` | 3 s of any waiting | 3 s with nothing in progress |
| Screen | Try again beside the pending grid or kept rows | shown while retrying | hidden while `loadingBots` |
| Screen | failure after the retries are spent | shown | shown, with Try again |

## Verification

Fail-first, each run against `origin/goat2` sources for the changed production files:

- `packages/client-runtime/src/goat2/botMethods.rosterBudget.test.ts` "a platform roster budget
  lets the first read wait out a slow catch-up, and still bounds it": without the method wiring the
  read had already failed at 8 s. After: answers at catch-up and the owner-keyed read ends at 15 s.
- `apps/mobile/src/connection/runtime.test.ts` "gives every bot roster read the phone's longer
  budget at startup": `expected 3000 to be 15000` without the startup call.
- `apps/mobile/src/features/goat-bot/useMobileBotRoster.test.tsx`: four new or revised retry tests
  failed on the base hook (`expected 'Bots did not answer in time.' to be null`, roster not
  pending while a retry was ahead).
- `apps/mobile/src/features/workspace/BotsTabScreen.test.tsx`: three new tests failed on the base
  screen (Try again shown while reading, skeleton replaced by the failure after 3 s while connecting).

Revised existing expectations, by design of this fix: `useMobileBotRoster.test.tsx` "retries a
failed Hub roster within its budget per owner…" (was once per owner) and "shows an honest roster
failure… once its retries are spent" (was at once), and `useMobileBotRoster.perf.test.tsx` "shows
mapped live cards on cold open and on timeout…" (now quiet while the retry is ahead).

Gate results are in the PR description.

NOT RUN: on-device or Simulator reproduction over a real Pen relay. The 3 s, 2 s and manual-retry
sequence matches the report, but the cold catch-up time on the owner's phone was not measured. The
coordinator owns the Release Hermes Simulator boot and screenshot evidence.
