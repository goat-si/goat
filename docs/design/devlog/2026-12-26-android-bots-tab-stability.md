# Android Bots tab: a heavy bot chat and a Hub that cannot take a message

Branch `fix/android-bots-tab-stability`, base `goat2` at `8bb2f7c8a7`. Related: PR #7461 (`fix/android-link-tap-hardening`)
fixes the `PlaceholderSpan is not laid out yet` render crash in `RichMarkdownText.kt`; this branch does not touch that file.
Host side: `FIX-HOST-BRAIN-FENCED-STALE-LOCK` (host sentences below).

## Goal

A beta tester (Samsung, GOAT 2 Native 12/26) reported (1) the app closing and restarting about three times when the Bots tab
opened a bot chat with a long history, and (2) messages to a bot that waited about 5 s and were then refused while the host's bot
session was `brain_fenced`. Done: a heavy bot chat opens without unbounded pages or main-thread page work, a burst of live
updates does not rebuild the chat once per update, and a fenced send reads as plain, localized words.

## Evidence

- Reported: the symptoms above (coordinator, 2026-12-26). No crash trace or logcat was available, so which failure the device hit
  (the #7461 exception, an ANR or memory pressure) is **not proven** on the device.
- Inferred from code, then reproduced by the tests below:
  1. `apps/mobile-android/.../features/bots/LiveGoatBotThreadPages.kt` `readNewest` asked `read_page` for 100 lines with no
     `maxBytes`. Without it the host has no byte budget (`crates/goat2-host-ws/src/ws/replay.rs` `local_page`, the `else` branch
     reads `store.read_page(limit)`), so a page of long tool outputs can reach the 8 MiB frame cap; over it the host answers
     `payload_too_large` and the bot chat never loads its newest page (unlike `LiveThreadOlderPages`, which retries with 1 line).
  2. `LiveGoatBotFullService` ran `showSaved`, `open` and `loadOlder` on the view model's main dispatcher, so the saved page
     load, every page parse (`parseThreadPage`, `linesOf`, the merge) and `LiveThreadPageCache.saveNewest` (which parses the
     saved and new page again) ran on the main thread. Threads already move this to `runtime.ioDispatcher`
     (`LiveGoatCoreClientRuntime.loadOlderThreadHistory`).
  3. `GoatBotFullViewModel.ensureLiveUpdatesStarted` collected `observeUpdates()` without conflation, so every streaming delta,
     card and roster tick queued one full `refreshFromLocalState` (projection of every entry) plus a timeline rebuild on Main.
  4. `brain_fenced` arrives in Kotlin as code `failed_precondition` plus the host's English sentence: the client FFI drops
     `reason` (`crates/goat2-client-ffi/src/native_client_ffi/ingest/parser.rs` `extract_rpc_error_details`), and the outbox
     path drops the code as well. The bot chat showed the host sentence as is.
  5. `BotsRosterContent.kt` keyed pinned rows by ids joined with commas, so ids holding commas could give two rows one
     LazyColumn key (`IllegalArgumentException`). Unlikely with generated ids; fixed because it is one line.

## Decisions

- `read_page.maxBytes = 512 KiB` for the newest page of a bot chat (`PAGE_MAX_BYTES`). Hosts older than `maxBytes` ignore it
  (`crates/goat2-contracts/src/subscribe/client_frame_thread_reads.rs`). Older pages keep their existing `payload_too_large`
  fallback and are now read off the main thread.
- Page reads, the saved page and older pages run in `withContext(runtime.ioDispatcher)`; state goes through the existing
  concurrent maps, `MutableStateFlow.update` and `sync.pageLock`, as for threads.
- Live updates are `conflate()`d: each refresh reads the current state, so one refresh after a burst shows all of it.
- `LiveGoatBotHostRefusals` maps the host's sentences (exact texts confirmed by the host lane) to four localized texts, in all
  nine app locales (`strings_b35_bot_hub.xml`):

  | Host sentence | Kind |
  |---|---|
  | The Hub is moving to another computer. Try again when the transfer ends. | MOVING |
  | The Hub is unavailable: this computer is not connected to it. Check the connection and retry. | UNREACHABLE |
  | The Hub is locked on this computer: its bots stay frozen until it finishes joining. Keep your computers online and retry. | LOCKED |
  | The Hub could not accept this message. Check the connection and retry. (and older fence sentences) | BUSY |

  A refusal with another code, or without fence words, keeps the host's own sentence.

## Proof

Commands run in `apps/mobile-android` on this branch (Linux, JDK 21, Android SDK 36):

- Before the fix: `./gradlew :app:testPreviewDebugUnitTest --tests 'si.goat.mobile.Beta33BotHistoryTest' --tests
  'si.goat.mobile.features.bots.BotsTabStabilityTest'`: 30 tests, 5 failed for the expected reasons (no `maxBytes`; a saved-page
  load on the main thread; the raw host sentence; 200 rebuilds for one burst; two identical pinned-row keys).
- After the fix: see "Update 2026-12-26" below.

## Open

- NOT RUN: the change on a real Samsung device with the tester's chat; no crash trace was available.
- Follow-up (host lane): forward `reason` through the client FFI so clients need not read sentences.

### Update 2026-12-26: after the fix

- `e334bed0e2` (fixes) and `801c418e3b` (review round 1: a host older than `maxBytes` gets the newest page asked again with
  10, then 1 line after `payload_too_large`; a Hub refusal marked unavailable stays an Offline error).
- Observed: `./gradlew :app:testPreviewDebugUnitTest --continue` on `e334bed0e2`: 5,983 tests, 3 failed, 30 skipped;
  `testPreviewDebugComposeUnitTest` (one JVM per class): 727 tests, 0 failed, 1 skipped. The 3 failures:
  `AndroidTF5AShellPushResilienceTest.and_p0_2_...` and `M3IntAndroidRound5FixesTest.issue6715Parity_...` pass when run alone
  (time-sensitive tests during a host overload); `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails the same way on
  the base `8bb2f7c8a7` (JDK 21 formats the time with a narrow no-break space; CI runs JDK 17).
- Observed: on `801c418e3b`, `Beta33BotHistoryTest`, `BotsTabStabilityTest`, `KoreanOneWordTest` and `*Localization*`:
  81 tests, 0 failed apart from the base's `Wave12FGoatBotFullTest` locale test.
- Observed: `node scripts/check-native-mobile-ratchets.ts --android`: all three Android ratchets PASS (0 files at 800+ lines).
- Review: Codex gpt-6.1-terra (high), round 1 on `e334bed0e2`: P0 none, P1 one (older hosts ignore `maxBytes`), fixed in
  `801c418e3b`. Round 2 on `801c418e3b`: P0 none, P1 none.
- NOT RUN: `testDevDebugUnitTest` and `testProductionDebugUnitTest` (CI `ci:mobile` runs them), `assemblePreviewDebug`, and a
  live check on the `goat-dev` emulator or a Samsung device.
- NOT RUN: `scripts/disk-preflight.sh` passing: it reported 136 GB free but exits 1 on this Linux VM because cargo there does not
  use kache and OpenSSL headers are missing; the Gradle-only runs above do not use either.

### Update 2026-12-26: Hub refusals after #7483

- `#7483` (`a88ad413710`) finalised the away sentence ("The Hub is unavailable: it did not confirm that this computer may
  answer. ...") and refuses a moving or locked Hub also with reason `not_available`, which goes on the wire as code
  `unavailable` (`crates/goat2-host-api/src/api/commands.rs`). `LiveGoatBotHostRefusals` accepts both codes; the Hub's words
  are still required, so "bots are not enabled on this host" stays the host's own text.
- Observed: `Beta33BotHistoryTest` 25 tests, `BotsTabStabilityTest` 8 tests, 0 failed; Android ratchets PASS.
