# iOS idle CPU on a large fleet, and the Bot Home work cap

## Goal

The native iOS app stays cool while nobody touches it, on a phone paired to 21 machines with
thousands of threads. Bot Home shows a short work list and folds the rest.

## Baseline & Audit Evidence

- Base: 8f169bb2952654f186caf2a2c9edef1d20426d52 (Build 21), 2026-12-22.
- Reported (owner, 2026-12-22): the phone gets warm on Build 21, and Bot Home lists 12 or more rows.
- Observed on a paired simulator, Release builds, 1 s CPU samples and stack samples:
  - The idle Threads tab averaged 62% of a core with peaks of 145%. Settings idled at 0-10%.
  - WebKit used about 0% while idle, and its processes exited after leaving the thread.
- Causes, from the stack samples and the code at the base:
  1. Each live card event rebuilt the fleet snapshot, projected the whole Threads list and ran the
     thread search again. A newer event cancelled the projection in flight and its result was lost.
  2. GoatDestinationRegistry.canDraw built the whole screen to answer yes or no.
  3. GoatBotRouteScreen seeded a model, sorting the fleet, each time SwiftUI created its value.
  4. An open thread sorted every card on each workspace event to find its own.
  5. Bot Home filed failed and limited runs under waiting, which had no cap. RN files them under
     done (packages/client-runtime/src/goatBot/botWork.ts).

## Decisions

- Live refreshes rest at least 1 s between passes. The first event after a quiet spell is not held.
- Threads list projections caused only by live data share one pass per 1-3 s, longer when a pass is
  slow. Search, filters, folds and row actions project at once. A pass in flight reaches the screen.
- Live changes reload the host page at most every 3 s.
- Host-scoped ids are parsed on bytes, with the old parse kept for unusual input.
- Bot Home shows at most 6 running or waiting rows, at least 3 of them waiting rows when there are
  that many, plus 2 finished rows. Show more (N) adds 20 rows at a time. RN does not cap running and
  waiting rows; this difference was requested.
- Bot Home builds its work list only while it is open.

## Branch & Commits

goat2_ios_b22_thermal_cpu_bot_home_cap: f1c6b5e94b, 984645d24b, d303ba0707, 1b1955341b.

## Verification

Live fleet traffic changed during the day, so builds were alternated on the same simulator. Percent
of one core. Windows without a live link, without the app, or on the wrong screen are left out.

| Idle window | Build 21 avg / peak | This branch avg / peak | Seconds above 50% |
|---|---|---|---|
| Threads tab | 24.2 / 146.9 (10 windows) | 7.3 / 26.7 (6 windows) | 22% -> 0% |
| Threads tab, alternating runs only | 16.9 / 141.8 (7 windows) | 7.3 / 26.7 (6 windows) | 18% -> 0% |
| Active thread | 24.0 / 194.8 (4 windows) | 8.9 / 40.9 (3 windows) | 13% -> 0% |
| Bot Home open | 7.8 / 51.3 (4 windows) | 3.6 / 30.8 (4 windows) | 0.8% -> 0% |

- Three Build 21 Threads windows and one active thread window predate the alternating runs, when the
  fleet was busier.
- The first alternating pairs ran f1c6b5e94b, the last two ran 1b1955341b.
- Bot Home on the simulator: 5 rows and Show more (2915). Show more reveals 20 rows and Show less folds
  them again.
- Tests: 22 new tests pass. Three of them were seen failing on the base first.
- Full macOS suite, base against branch: the same failures and the same 13 crashing tests on both,
  plus one timeout on the branch that passed 8 of 8 alone.
- File length ratchet 0 / 0, discipline 0 findings, swift build with warnings as errors passes.
- Independent review: PASS on 1b1955341b after three rounds, no open P0, P1 or P2.

NOT RUN: a real phone, energy or temperature measurements, the agents capsule (it never appeared in
the threads used), Korean interface on the simulator, CI.

## Open Items

- P3: children of a launch group whose fetch takes more than 3 s can appear up to 3 s late.
