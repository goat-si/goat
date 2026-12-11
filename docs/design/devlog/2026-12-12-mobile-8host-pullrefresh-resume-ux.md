# 2026-12-12 Mobile: 8-host connection priority, pull-to-refresh, lazy hydration, resume without freezing

Branch `goat2_feat-mobile-8host-pullrefresh-resume-ux`, base `origin/goat2` `ed6cc456f96`.
Status: P (plan). Updated as the work moves.

## Problem

A phone paired with eight GOAT hosts shows its first usable screen and chat replies more slowly than a phone paired
with one host, freezes for a moment when it returns from the background, and offers no pull-to-refresh on the thread
list, the bot chat or the thread timeline.

## What the code does today (source audit at `ed6cc456f96`)

Dialing does not grow with the host count. With one-hop demand the phone dials at most the entry host plus the
focused host (`apps/mobile/src/connection/governor-instance.ts`, `packages/client-runtime/src/connection/registryDemand.ts`).
The work that grows with N is JavaScript run in one burst:

| # | Stage | What scales with N | Viewed host first? |
|---|---|---|---|
| 1 | Cold start cache hydration | every machine's cached shell is read, row-parsed, digested and schema-decoded at once (`apps/mobile/src/state/threads.ts` `cachedShellSnapshotAtom`, `apps/mobile/src/connection/environment-cache-store.ts` `loadShellFromRows`, `shell-cache-rows.ts` `assembleShellRows`), and each result rebuilds the cross-machine lists | no, catalog order, all concurrent |
| 2 | Resume wakeups | every supervisor receives every wakeup; an idle (not desired) supervisor republishes a new but identical `available` state object on each one (`packages/client-runtime/src/connection/supervisor.ts` run loop, `supervisorState.ts` `availableState`), and `stateAtom` forwards it without an equality check (`packages/client-runtime/src/state/connections.ts`) | n/a, N publishes per wakeup |
| 3 | Resume resubscribe | after a long background every live shell resubscribes in the same tick (`packages/client-runtime/src/state/shell.ts` `foregroundResubscriptions`, `wakeups.ts` `shouldResubscribeAfterWakeup`) | no |
| 4 | Keychain catalog load | all credentials load before the registry builds any entry (`apps/mobile/src/connection/catalog-store.ts`) | no (follow-up, see below) |
| 5 | Wake retry window | the fast 30 s retry window is armed only for supervisors already desired when the wakeup lands | order dependent (follow-up) |

None of the three main scroll surfaces has a pull-to-refresh control: Home (`apps/mobile/src/features/home/HomeScreen.tsx`),
bot chat (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx`) and the thread timeline
(`apps/mobile/src/features/threads/ThreadFeed.tsx`). The thread timeline already loads earlier history when its top edge
comes near, so a pull there must not compete with that.

## Standard UX we follow (platform guidelines, read 2026-12-12)

1. Draw the cached screen first, within one frame, on cold start, resume and host switch. Never block on the network.
2. Background sync never shows the pull spinner. Connection state lives in the existing header and notice chrome
   (offline, connecting, updating), which stays quiet when healthy.
3. Pull-to-refresh is a manual "check now" for what the screen shows. It starts at a clear threshold, gives one light
   haptic when it starts, keeps the spinner up until the check finished (new content visible or failure known), and
   a repeated pull while one runs joins it instead of starting another.
4. On Android the spinner needs a real true-to-false cycle; a refresh that finishes at once still shows briefly.
5. Catch up with deltas from the saved cursor, viewed host first, the rest later in small slices.
6. Reconnect on background to active only; one slow host never blocks or blanks the others.
7. Long work is split and handed to idle time (`requestIdleCallback` on React Native 0.88; `InteractionManager` is gone).

## Design (Part 9 boundary)

Four small seams, each a pure module with injected clock and scheduler so the Part 9 transport and Rust core can sit
underneath without touching them:

- **Viewed environment** (`packages/client-runtime/src/connection/viewedEnvironment.ts`): one module value, the
  machine the person is looking at (focused, else home). Mobile sets it where it already sets registry demand.
- **Hydration scheduler** (`packages/client-runtime/src/connection/hydrationScheduler.ts`): runs per-machine
  hydration tasks with the viewed machine first, then the rest one at a time with a yield to the host between them,
  so no single frame decodes eight caches. Promotion re-ranks queued work when the viewed machine changes.
- **Foreground resume stagger** (same module): after a long background the viewed machine resubscribes at once and
  the other live shells follow with a short stagger; bursts of wakeups inside the stagger fold into one resubscribe.
- **Supervisor state equality**: a supervisor does not republish a state equal to the one it holds, so a wakeup costs
  nothing for idle machines.
- **Shell resync request** (`requestEnvironmentShellResync` in `packages/client-runtime/src/state/shell.ts`): an
  explicit, awaited delta catch-up for one machine, settled by the next completion marker or snapshot, or by failure.
- **Pull-to-refresh controller** (`apps/mobile/src/state/pullRefreshController.ts` + hook): coalescing, minimum
  visible time, start haptic, honest outcome; Home, bot chat and the thread timeline wire it.

The open Part 9 PRs (#5284, #5289, #5281) own `crates/goat2-mobile-transport/**`,
`crates/goat2-host-mesh/src/offline_trust/**`, `apps/mobile/src/features/watch/**` and
`apps/mobile/src/connection/{transportNegotiation*,schemaBinaryCodec*,penSocket.ts}`. This change edits none of them.

## Follow-ups outside this change

- Keychain catalog load for the viewed machine first (stage 4).
- Arm the wake retry window when demand promotes a machine shortly after a long wakeup (stage 5).

## Verification

NOT RUN: everything (plan stage).
