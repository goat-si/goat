# 2026-12-12 Mobile: 8-host connection priority, pull-to-refresh, lazy hydration, resume without freezing

Branch `goat2_feat-mobile-8host-pullrefresh-resume-ux`, based on `origin/goat2` `d735bba7471` (first audit at `ed6cc456f96`).

## Goal

A phone paired with eight GOAT hosts reaches its first usable screen and chat as fast as a phone paired with one,
returns from the background without a freeze, offers a standard pull-to-refresh on the thread list, the bot chat
and the thread timeline, and never loses a thread row from the list while a machine is offline or still loading.

## Baseline and audit evidence (read at `ed6cc456f96`)

Dialing does not grow with the host count: one-hop demand dials at most the entry host plus the focused host
(`apps/mobile/src/connection/governor-instance.ts`, `packages/client-runtime/src/connection/registryDemand.ts`).
The work that grows with N is JavaScript run in one burst. Observed in code:

| # | Stage | What scaled with N | Viewed host first? |
|---|---|---|---|
| 1 | Cold start cache hydration | every machine's cached shell read, row-parsed, digested and schema-decoded at once (`apps/mobile/src/state/threads.ts` `cachedShellSnapshotAtom`, `apps/mobile/src/connection/environment-cache-store.ts`, `shell-cache-rows.ts`) | no |
| 2 | Resume wakeups | every supervisor got every wakeup; an idle one republished a new but equal `available` state each time (`packages/client-runtime/src/connection/supervisor.ts`, `supervisorState.ts`), forwarded without equality by `state/connections.ts` | n/a |
| 3 | Resume resubscribe | after a long background every live shell resubscribed in the same tick (`packages/client-runtime/src/state/shell.ts`) | no |
| 4 | Keychain catalog load | all credentials load before the registry builds any entry (`apps/mobile/src/connection/catalog-store.ts`) | no (follow-up) |
| 5 | Home rows | a live machine with nothing read yet showed no rows and overwrote its remembered rows (`apps/mobile/src/state/steadyShells.ts`); Home used cold-start cached rows only while every machine was empty (`apps/mobile/src/state/threads.ts`) | n/a |

None of Home (`features/home/HomeScreen.tsx`), bot chat (`features/goat-bot/GoatBotScreen.tsx`) or the thread timeline
(`features/threads/ThreadFeed.tsx`) had a pull-to-refresh control.

## Standard UX we follow (platform guidelines and published engineering notes, read 2026-12-12)

1. Draw the cached screen first on cold start, resume and host switch; never block on the network.
2. Background sync never shows the pull spinner; connection state stays in the existing header and notices.
3. A pull is a manual "check now" for what the screen shows: one light haptic when it starts, the spinner stays
   until the check finished, and a second pull while one runs joins it.
4. The refreshing flag is controlled and needs a real true-to-false cycle (Android); a minimum visible time covers it.
5. Catch up from each machine's own cursor, viewed machine first, the rest in a bounded queue; background machines
   keep a cheap session and upgrade when opened.
6. Reconnect on background to active only; jitter retries; one slow machine never blocks the others.
7. Split long JavaScript work and yield to the host (`requestIdleCallback` era; `InteractionManager` is gone).
8. Do not combine pull-to-refresh with a chat list whose top edge loads older history.
9. Every gesture refresh should also have a gesture-free action (accessibility); see follow-ups.

## Owner architecture rules (2026-12-12)

- **Zero-Disappear**: a thread row leaves the list only on a host tombstone (deleted or archived). A machine that is
  offline, not dialed yet, moving between live and sleeping, or whose cache read failed keeps its rows and shows its
  status only.
- **Two-tier local cache**: Tier 1 thread summary index per machine (2,000 to 5,000 per machine, about 20k total;
  pinned, running, unread and bot rows never evicted); Tier 2 transcript LRU (100 to 150 MB) with main and member bot
  conversations pinned and the 30 to 50 most recently opened coding threads kept.
- **One hub socket**: keep the resident hub socket alive across network changes and receive the other machines' card
  deltas through it; direct upgrade only on demand.

## Design (Part 9 boundary)

Small pure seams with injected clocks and schedulers, so the Part 9 transport and Rust core sit underneath unchanged:

- `packages/client-runtime/src/connection/viewedEnvironment.ts`: the machine the person is looking at (focused, else
  home), set by `apps/mobile/src/connection/one-hop-demand-loop.ts` after focus resolution.
- `packages/client-runtime/src/connection/hydrationScheduler.ts`: viewed machine runs at once; others one slot at a
  time (live before sleeping) with a host yield before each start; a 2 s hold limit lets at most two overlap;
  queued work is promoted when its machine becomes viewed; interruption while queued drops the waiter. **Off by
  default**; only the mobile runtime turns it on, so desktop and web behave as before.
- `packages/client-runtime/src/state/shell.ts`: live shell cache loads go through the slot; after a long background the
  viewed shell resubscribes at once and the others 150 ms apart, wakeups during the wait fold into one, promotion fires
  at once; the cursor path is unchanged.
- `supervisor.ts` skips publishing a state equal to the current one (`supervisorStatesEqual`).
- `packages/client-runtime/src/connection/checkNow.ts`: one bounded check (10 s): probe the current session; else retry
  and follow states until a session (same or replaced) answers; `failed` at once when the device has no network.
  Exposed as `EnvironmentRegistry.checkNow` (skipped outside active demand).
- `packages/client-runtime/src/state/threads.ts` `requestThreadCatchUp`: resubscribes the open thread and settles only on
  the completion marker of an attempt that started after the request; hosts without the marker answer `unconfirmed`.
- Mobile: `state/pullRefreshController.ts` (coalescing, 600 ms minimum, 10 s cap, abort) and
  `state/use-environment-pull-refresh.ts`. Home checks the in-demand machines; bot chat and the thread timeline check
  their machine, then catch the conversation up. The thread timeline offers the pull only once the start of the
  conversation is loaded (otherwise its top edge keeps loading earlier history); the bot chat not while its history
  is still loading. No new banners or strings: existing connection notices stay the truth.
- Zero-Disappear: `state/steadyShells.ts` never stores an empty value as remembered rows and falls back to remembered,
  then cached rows for a live machine with nothing read; `state/homeCachedRows.ts` adds cached rows only for enabled
  machines not read yet and never brings back archived or deleted rows.
- Tier 2 (within existing persistence): `connection/thread-baseline-retention.ts` pins bot conversation baselines
  (never evicted for space), keeps 40 most recently opened ordinary threads, total budget 24 MiB applied to ordinary
  threads first; older indexes are still read.

The open Part 9 PRs (#5284, #5289, #5281) own `crates/goat2-mobile-transport/**`,
`crates/goat2-host-mesh/src/offline_trust/**`, `apps/mobile/src/features/watch/**` and
`apps/mobile/src/connection/{transportNegotiation*,schemaBinaryCodec*,penSocket.ts}`. This change edits none of them.

## Review

- Plan audit (independent reviewer, 2 rounds): round 1 FAIL (3 P1 on the pull contract), round 2 FAIL (2 P1); the lead
  folded both into the plan (attempt-correlated thread catch-up, same-session-aware check).
- Code review (independent reviewer, 2 rounds): round 1 FAIL (2 P1: cached-row fallback ignored disabled machines and
  tombstones; bot baselines evictable for space), fixed with RED-first tests; round 2 PASS, 0 P0/P1. P2s fixed:
  check cancellation, no bot chat pull while history loads.

## Follow-ups

- Tier 1 index: the per-row shell cache has no 2,000 to 5,000 row target per machine and does not store older settled
  rows, so offline the older-settled shelf shows a count it cannot open. Needs a summary index store.
- Tier 2 transcript store with a 100 to 150 MB byte budget and 150 to 200 bot turns pinned (today: baselines capped at
  256 KiB per thread).
- Hub-aggregated card deltas over the single resident socket.
- Keychain catalog load for the viewed machine first; wake retry window when demand promotes a machine shortly after a
  long wakeup.
- A gesture-free refresh action on Android (overflow menu) without changing the Home top bar order.
- A machine whose host needs an update (`unsupportedReason`) leaves the enabled set and hides its rows.

## Verification

Observed at `f0d8f624a7a` on top of `origin/goat2` `d735bba7471` unless noted.

- RED-first: each new behavior test was run against the code before its fix and failed for the stated reason
  (supervisor idle republish, scheduler order, staggered resubscribe, burst folding, promotion, checkNow offline,
  thread catch-up attempt correlation, cached-row tombstone and disabled-machine cases, bot baseline pinning, bot
  chat pull while history loads, viewed-machine wiring, Home and thread-timeline pull wiring); then passed.
- `packages/client-runtime` full suite: 430 files, 4865 tests passed (at `2cc826d8225`; the package is unchanged since).
- `apps/mobile` full suite at `f0d8f624a7a`: 961 files passed, 7 failed (8876 tests passed). The 7 failures also occur on a clean `origin/goat2` `6a2386c01f9` (see below). At `2cc826d8225` 9 files failed: 7 fail the same way on a
  clean `origin/goat2` `6a2386c01f9` (bot roster, edit sheet, timeline-row files and Bots tab suites: missing
  `__DEV__`, a mock export and a parse failure), one was our Frame-0 regression (fixed in `f0d8f624a7a`), one
  (`SettingsMemoryRouteScreen.goat2`) passes alone and failed only under a load average above 20.
- Guards: `reactCompilerCoverage`, `colorClassCoverage`, `legendListGuard`, `i18n/catalogs` pass for every file this
  change adds or edits.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` (9 locales), `node scripts/check-discipline.ts
  origin/goat2 HEAD` (0 findings): exit 0.
- iOS Simulator (`GOAT Dev iPhone`), Release build of this head (`APP_VARIANT=development`, `PEN_CHANNEL=dev`, Hermes
  bytecode v99, ad hoc signed, `codesign --verify --deep --strict` ok), paired over Pen to an isolated seeded GOAT Dev
  host (`scripts/mobile-paired-e2e.ts --platform ios --open-bot`), driven with GOAT Phone Use:
  - past the splash into the live UI; 0 React Native JS error or fault log entries.
  - Threads list populated with rows from three paired machines while two are offline (`All machines · 1/3`,
    `Priority (14)`): rows of unreachable machines stay listed.
  - With the scratch host paused, the list showed `All machines · 0/2`, a reconnecting chip and the offline notice
    while every row stayed (earlier build of this branch).
  - After 45 s in the background, the populated list is on screen in the first frame captured after return and stays
    identical for 12 s (no blank, no freeze).
- Fallbacks used: `xcrun simctl io screenshot` only to save PNG files and to sample frames during a Phone Use gesture
  (Phone Use runs calls in order, so it cannot capture mid-gesture, and its images are not files); all input went
  through Phone Use.

NOT RUN: a captured frame of the pull spinner on the simulator. Phone Use flick swipes scrolled the list but never
showed the top edge stretching or the spinner (six attempts, including with the host paused so a check would take
seconds); its controlled `place` drag is refused by policy (`policy_denied`). The pull wiring, coalescing, minimum
visible time and outcome are covered by screen-level and controller tests only; a person's pull on a device is
unverified.
NOT RUN: Android emulator; physical devices; an 8-host fleet (the simulator run had three paired machines).
NOT RUN: Windows and full CI (`ci.yml lane=full`).
Observed while testing: the shared simulator shut down twice during full local `apps/mobile` test runs at load
averages above 20; cause not determined.
