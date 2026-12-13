# iOS first-message header clearance

## Diagnosis

The reported TestFlight failure was a timestamp and first bubble behind the navigation bar.
At `9c0b9e1923acd0bf553821e501e085d21205bff7`, both feeds default to native
(`apps/mobile/src/perf/part12Flags.ts:27–28`). The following paths are relative to `apps/mobile/`.

- `src/features/goat-bot/GoatBotNativeFeed.tsx:264–277,380` switches from the empty RN chat to a native view without a top inset. `src/features/goat-bot/GoatBotScreen.tsx:344,1089` computes the remaining header overlap but gives LegendList zero.
- `src/features/threads/ThreadDetailScreen.tsx:375,1472` measures the header but passes zero. `src/features/threads/ThreadFeedNativeAdapter.tsx:567` respects that explicit zero. The RN fallback independently uses the whole header at `src/features/threads/ThreadFeed.tsx:257–259`, even when the automation strip already reserves it.
- `modules/goat-thread-feed/ios/GoatThreadFeedView.swift:49,112–119,259–264` disables automatic adjustment and subtracts the supplied top inset. A pinned short feed returns logical zero on both content and inset changes in `modules/goat-thread-feed/ios/FeedPolicies.swift:137–139,148–152`. With the missing input, physical zero follows directly.
- GOAT 1 at `916b5ccc1b2` also used zero for Bot (`src/features/goat-bot/GoatBotScreen.tsx:805`) but compensated project scrolls (`src/features/threads/ThreadFeed.tsx:3108`).

## Plan review

Use the part of the measured header still overlapping the list. Keep UIKit automatic adjustment for RN and use that same overlap in LegendList's negative scroll limit. The Astra audit caught the project RN override when a strip is visible. Its recheck passed after the plan made explicit zero authoritative.

## Baseline checks

- The focused mobile suite passed 360 tests in 43 files. Mobile typecheck and ratchets passed.
- The Xcode peer compiled the simulator SDK target. The Catalyst harness passed 346/347 checks. In the long catch-up test, the raw scroll to h1000 left tail following enabled while heights settled. In an isolated rerun, changing only the test jump to the feed's own `scrollToRow` released the pin and passed 347/347 with the original cell assertion.
- On the archived base, an isolated UIKit probe applied a date and user row to one view. The missing Bot inset and explicit project zero both produced offset 0 and date y=0. Both failed the y≥118 assertion. A late top of 118 produced offset −118 and date y=118. Exactly these two negative controls failed (267/269). This rules out a missing pinned-anchor update.
- Both audits identified the strip case. Grok also identified the pending adapter change in #5988. Its author needs to keep explicit zero authoritative before adding the paging control height. The coordinator received this finding.

## Change and proof

- `67deafa280e121c3eba6a161d58ad41171f4f1ed` added regression assertions. On the original screens, `pnpm --dir apps/mobile test GoatBotScreen.nativeFeed GoatBotNativeFeed.test ThreadDetailScreen.parity ThreadFeed.cached-reveal` failed five assertions in four files. The Bot native property was undefined, the Bot list and project screen supplied zero, and project RN used 88 despite an explicit zero.
- `235a7f23a08b8632fd2b32d752d597478cb9b46d` passes each screen's remaining overlap through to the feed. The project screen observes the strip's layout because its visibility depends on internal host and stop state. No production Swift or Kotlin changes.
- `pnpm --dir apps/mobile test GoatBotScreen. GoatBotNativeFeed.test goatBotNativeRowMapper goatBotListEnd useGoatBotEarlierHistory ThreadDetailScreen. ThreadFeed. threadFeedNative MobileAutomationStrip modules/goat-thread-feed/contract --maxWorkers=6` passed 364/364 across 43 files, including the four regression files and an Android fallback assertion.
- The Xcode peer ran `bash apps/mobile/modules/goat-thread-feed/tests/run-ios.sh` with the unchanged production module and verified test file SHA-256 `89ed3c281dd59032e131c110a6259ba97740fcf409b8048c2766848bb5725dc0`. Simulator SDK compile succeeded. Catalyst passed 374/374 including empty, first send, late measurement, streaming, keyboard, rotation and short reset.
- Mobile typecheck, changed-file oxlint and discipline passed. No generated debug bundles. The installed Expo packages ship their own prebuilt symbols.
- NOT RUN: Kotlin JVM assertions. The runner exited 127 because kotlinc was unavailable. Android continues to use its existing padding with no new Bot native inset prop.
- NOT RUN: Release Hermes screenshots in this lane. The coordinator owns the paired before and after captures on the pushed head.
