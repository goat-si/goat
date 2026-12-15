# First populated Bot Home on a paired launch

The local candidate `4a207fa91d6` reduces work before the first usable Bot list. Compare it with `513c82f480f` under the same conditions. The 3,081 ms result in the [migration record](2026-12-15-mobile-native-migration.md) came from a different run. Its 104 ms interval started after the Rust socket opened.

## Priorities and checks

1. Avoid loading split-only lists, notification registration and widget bridges on ordinary phone startup. Keep actual mounts synchronous, relay cleanup synchronous when loaded, and power intervals unchanged. Fifteen launch graph checks failed on eager imports. The revised source graph reaches 1,664 workspace files on iOS and 1,612 on Android, down from 1,828 and 1,797. These are static reachability counts.
2. Read the activity identity only for a supported target. Pen does not consume this presence RPC. Wait for an eligible session within the existing deadline, cancel stale waits on changes and do not poll. Load legacy notice dismissals only with an eligible subject and check activation and disposal again. The binding, identity and permission rules for the machine socket are unchanged.
3. Begin loading the database and file-system modules together. The version query also checks the four required tables and three indexes. An intact v2 database avoids the extra exclusive schema transaction. GOAT 1 at `bd37d35b333`, `apps/mobile/src/persistence/mobile-database.ts` lines 283–320, could also write version 2. Checking only that number would leave earlier files without required objects. Repair and migration stay on the original path. Startup optimize and final checkpoint remain.
4. Defer speculative conversation imports while the visible Bot Home is waiting on data. Previously booked jobs from the dock also yield. Taps and explicit links bypass that wait. Release the hold on usable profiles, offline state, failure or departure. Keep keyboard warmup in its original position to avoid taking focus from an input later.

The scoped regression runs exposed the unconditional v2 schema transaction, unwanted reporter and notice reads, a failed presence report before a session, stale delayed notice reads and an unbounded offline preload hold. The corrected targeted run passed 1,345 checks across 144 files with the optional fleet measurement skipped. Independent source reviews found no blocking issue in the integrated candidate.

## Simulator comparison

Release Hermes, development channel, same existing iPhone 17e simulator, isolated Replay host and paired data. The clock starts at process creation. The last marker is the native frame with three live profiles. Each sample also required the Rust-open event in that process and the three distinct GOAT, Atlas and Scout buttons. A camera or network measurement is outside this test.

| Scenario | Reference | Candidate |
| --- | ---: | ---: |
| Full app restart, no reinstall, three per build | 3,055 ms | 2,913 ms |
| First frame to Rust open on those restarts | 1,285 ms | 1,179 ms |
| Keychain lookup events before open on those restarts | 27 | 23 |
| First launch after replacing the installed build, six per build | 3,502 ms | 3,366 ms |

All entries are medians. The restart runs were sequential by build. Raw milliseconds were 3,001 / 3,104 / 3,055 and 2,786 / 2,918 / 2,913. Replacement runs used ABBA BAAB ABBA with A as reference. Their ranges overlap, and each build was faster in three of six adjacent pairs. Host load varied. There is no p95 or general speedup claim. An earlier three-way run gave 3,446 ms for the baseline, 4,026 ms for a candidate without the preload hold and 3,487 ms for an early variant with the hold. Those builds also differed in lifecycle fixes. This comparison does not isolate a causal effect.

The first simulator stopped emitting the Rust marker after two rapid replacements inside its activation health window. This is consistent with recovery to Go. Its runs were excluded from the final comparison, the recovery marker was left alone, and subsequent tests kept the app up through the health interval before replacement. The initial screen can still contain the splash. The first native logs do not measure pre-main work exactly.

The final paired run showed the seeded main conversation and a separate member composer. Android production Metro export on the verification host passed with Hermes bytecode. The bundled-module analyzer reported 4,399 to 4,142 startup modules including external dependencies and 6.15% less eager unminified source. Total Android bytecode increased by 11,124 bytes. This is a scheduling change, not a package-size saving.

NOT RUN: production deployment, real account actions, physical network or energy profiling, Android device launch or a full Android APK build for this JS change. The cause of a freeze reported on a physical phone remains unconfirmed.
