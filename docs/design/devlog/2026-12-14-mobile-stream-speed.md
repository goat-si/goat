# Mobile streaming performance

## Scope and baseline

The mobile trees at `32cec457f67` and integration base `deb3338fc8a` match. The latter adds web changes. Preserve the current React Native app, the native feed where available, and the existing RN handoff for richer content. The comparison targets shorter waits during streaming on iOS and Android. A faster component alone cannot establish how fast a phone feels.

## Bot chat

Observed on `deb3338fc8a` in `apps/mobile/src/features/goat-bot/`. After applying a batch, `GoatBotNativeFeed.tsx:200-235` asks for the latest window again. Even the same array went through indexes, filters and order checks in `goatBotNativeRowMapper.ts:479-513`. The original app at `916b5ccc1b2` used LegendList in `GoatBotScreen.tsx:785`. It had no native batch planner to lift.

- At `41f00754797`, skip acknowledged windows, scan stable positions and send field then text operations for each changed row. Use the existing structural comparison for any id or kind mismatch. The independent design review required asserting the precise operation order on a late mismatch. The second check found no P0 or P1. The original read-count test failed with 11 reads of a stable id. Afterward 71 tests passed. A seeded differential probe compared operations for 5,000 edits, reorders, kind changes, insertions and removals against the base, with zero differences.
- A second measurement showed mapping and eligibility still visited all messages. A React test failed with 12 reads of one historical id after the first change. At `047fe70bea5` the mounted feed can borrow its last verified simple window when the same immutable items, streaming set and captions are still present and only the last reply streams. It checks the latest text for rich content and validates the new row. Multiple sources, ambiguous ids, event actions, attachments, docked rows, new history and changed captions take the full path. No host, wire, eligibility rule or revision semantics changed.

## Measurements

Observed on Node 26.12.1 with the mobile Vite test runner, using both revisions in one process. The temporary test loaded the base mapper from `git show deb3338fc8a:apps/mobile/src/features/goat-bot/goatBotNativeRowMapper.ts` beside the current one. Each run built alternating user and bot rows with stable input objects and one live final reply. After mounting, 99 updates each appended one Korean phrase with a supplementary character. Each update ran mapping, native eligibility, batch planning, acceptance and the subsequent empty check. Assert one exact text append and no second batch. Alternate order each run, discard six warmup pairs, use 30 pairs. Values are milliseconds per 99 updates, nearest-rank p50 and p95. No React rendering, transport, native drawing or frame rate in these timings.

| Rows | Base p50 | Updated p50 | Base p95 | Updated p95 |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 0.732 | 0.112 | 1.099 | 0.167 |
| 220 | 4.441 | 0.137 | 4.773 | 0.190 |
| 1,000 | 25.119 | 0.284 | 27.454 | 0.339 |

The smaller chat missed the 10x target. A changed reply still needs parsing. Copying row references and checking positions are linear in the size of the window. Cold opening a chat and changing the structure still do a full pass.

## Verification

- `pnpm --filter @goat/mobile test goatBotNativeRowMapper GoatBotNativeFeed GoatBotScreen.nativeFeed GoatBotMarkdown.media --maxWorkers=2` passed 81 tests and `pnpm --filter @goat/mobile typecheck` passed on the code in `047fe70bea5`. An earlier pass with React Compiler coverage passed 2,107 tests before tightening attachment and dock guards.
- `node scripts/check-discipline.ts deb3338fc8a 047fe70bea5` passed. `pnpm check:ratchets` passed on the first change.
- `node scripts/mobile-paired-e2e.ts --platform none` with the installed host seeded five threads and a bot chat and stopped cleanly. This checks fixture setup only.
- NOT RUN: combined-head mobile CI, paired Release Hermes comparison and physical-device timings at this checkpoint.

## Bot verification follow-up

The integration branch `goat2_speed1214_integration` ran `pnpm --filter @goat/mobile test --maxWorkers=3` starting at `047fe70bea5` (1,108 files, 10,441 tests passed, one skipped). The production code was unchanged during the run. The audit requested explicit tests for stable history when a live reply grows into a table, a live visual or an image, plus attachment, dock, and event action checks. These were added during that run and verified separately on `793be12a480` with the same four focused filters and three workers (85 passed) and mobile typechecking (exit 0). The full run is not proof of the later test additions. Workspace typechecking with two workers, i18n, ratchets and discipline passed on this production tree.

## Long thread follow-up

Integrated `84d6825fe83` at `52cad176408`. The matched native adapter measurements in [the stream report](2026-12-14-mobile-long-thread-stream-perf.md) exclude an earlier probe using a different JS engine and mocked time. The mapper and sender run after the wire and projection. The separate `long-thread-perf.test.tsx:278-314,414-444` replay directly calls feed and presentation helpers on every event, bypassing that native adapter and the React hooks. An initial three-run comparison here went from 985 to 1,096 ms for the live turn. This cannot establish a native regression or a speedup.

A temporary instrumented copy counted 103 identical feed references in 253 updates. The live run occupied both the first and last rows, leaving zero safe boundaries for partial reuse. All 253 updates rebuilt the presentation. The new regression on `52cad176408` observed one item read where no scan was necessary. At `6e8056c9ac9`, an identical immutable feed with matching display state can reuse the whole result. Changes to run status, expanded sets, display, checkpoints, attempts or nodes and anchored messages still invalidate reuse. The cache snapshots the mutable output array and selection inputs. A crossing run with a changed feed still uses the full path.

Observed using the same replay with 28,281 synthetic lines (1,530 loaded), 248 events and five snapshots. In one Vite process, alternate the two versions of `threadActivity.ts` on each pair, discard the first pair, then take the median of five pairs. Only the build and presentation functions vary. Each pair showed lower live time. This measures synthetic work, including waits, outside device rendering.

| ms | 52cad176408 | 6e8056c9ac9 |
| --- | ---: | ---: |
| Cold open | 3.95 | 3.33 |
| 15 older pages | 226.16 | 224.96 |
| Live turn | 851.37 | 772.69 |
| Feed work inside the live turn | 231.65 | 157.05 |

The live turn time fell by about 9%. Paging barely changed. The React hooks already avoid some identical inputs, so these gains cannot be added to the native results. The focused `threadActivity threadFeedPresentation ThreadFeed.streaming-memo ThreadFeedNativeAdapter` run passed 104 tests. Mobile typecheck, oxlint and discipline passed. NOT RUN: device qualification of this combined change.

## Paired integration checks

- The unchanged production iOS build at `04478cf71e` booted to the seeded bot chat using a scratch Dev host. It later displayed offline. Input verification on that baseline was inconclusive.
- At `295938ad23c`, 10,458 mobile tests passed and one was skipped. At `814bb385c03`, the combined native and shared code opened a paired Replay conversation. The first automated input attempt returned an unknown outcome and did not visibly populate the field.
- On the same local Mac, `apps/mobile/modules/goat-thread-feed/tests/run-ios.sh` passed 284/284 checks on both `04478cf71e` and `814bb385c03`. Its 200-sample long message append measured 2.351 to 1.172 ms p50 and 54.054 to 23.465 ms p95. The 3,000-row, 937-operation catch-up took 1,188.3 to 403.1 ms in a single run each. Both runs include the Swift test reducer and Catalyst. These numbers differ from the isolated view-only measurements and are not iPhone frame times. The Catalyst test binaries warned about CFBundleDevelopmentRegion. The new interaction suite passed 57/57.
- On `00d167a1ece` including startup changes, the ad hoc signed, Hermes Release Dev simulator app passed launch, pairing to a seeded host and opening a live Replay thread. Phone Use observed the completed response, the editing keyboard, an English draft and its replacement by Korean text. Both the reply and Korean draft remained visible after a swipe. No message was sent. The app was not timed through the automation transport. The mobile suite passed 10,522 tests with one skipped. Mobile typecheck, oxlint and ratchets passed. Removing the unused preload duplicate afterward passed the focused 103 startup tests and mobile typecheck.
- The first Android build at `1fa9814f363` repaired a pre-existing compile error. The app installed but could not pair because the native Go library was built on the release channel. Exclude this build from timing comparisons and use the Dev channel for both APKs.

## CI follow-up for #6044

The first mobile shard in run 49302952019 tested the PR with #6032. The standalone head `f4c6f581dbe` passed 10,544 mobile tests and skipped one opt-in benchmark. On merge commit `00946619380`, `pnpm --filter @goat/mobile test routeInventory --maxWorkers=1` reproduced both failures. The new SettingsConnectors screen was missing from tracing, and the release count had grown to 102. Registered the screen in the settings group and asserted its classification, retaining the full route comparison. `pnpm --filter @goat/mobile test routeInventory startupModuleGraph SettingsConnectorsRouteScreen --maxWorkers=2` then passed 114 tests. Renew simulator evidence on the updated head.
