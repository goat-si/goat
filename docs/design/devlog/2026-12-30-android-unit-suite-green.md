# Android unit suite: from 268 failures to none outside #7944

## Goal

The Android unit tests that CI runs pass, so a new failure is visible again. Tests whose product behavior
changed on purpose follow that behavior, and product bugs the red suite was hiding are fixed.

## Baseline & Audit Evidence

Observed on `e4cdcaf8e0`, preview flavor, without the Rust library (as in CI): 5,865 tests, 268 failed, 24 skipped.

| Cause | Failures | Kind |
|---|---|---|
| Saved computers are dialed only while the app is in front (`LiveGoatCoreClientHostConnector.canAutoDialInForeground`, since `09b7e17717`). Test clients ran on a background app, so no socket opened | 252, of them 120 in files of #7944 | test harness |
| The thread list offered Fork on remote threads without reading `host_status.remoteSideChatFork` | 1 | product bug |
| #7824 dropped `dismissKeyboardOnTouch()` from bot chat, so a tap no longer released the field or ended a selection | 1 | product bug |
| 31 `secondary_ux` strings missing in seven languages, two Android-only strings in the file shared with iOS | 2 | product gap |
| Tests that expected older wording, limits or upload transport | 11 | outdated test |
| A reconnect helper connected a dial that had already been given up | 1 | test harness |

With the Rust library, `43961994af` (same Android and client core sources) fails 413 of 5,230 tests in the main task and 30 of 595
in the Compose task. The Compose number leaves out the 40 tests of `Beta22BotsAndNotesTest`, which never ends in that mode.

## Decisions

- `foregroundApplication()` in `testsupport/WindowCapture.kt` drives the real lifecycle entry point and is opt-in, so the
  background default stays visible. `UnavailableSettingsDispatchTest` checks both sides of the gate.
- The six test files of open #7944 are left alone. #7944 carries the same fix for them.
- `BotThreadRoutingLiveTest.aNotificationThatStartsTheAppFollowsToTheBotsChat` opens the Threads list, so it joins
  `rustListTestPatterns` (approved by the coordinator, because #7944 edits that file too).
- No test was deleted. Every failing one still checks behavior that ships.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/android-unit-suite-green` | Android unit suite lane | this entry | see the pull request |
| `refactor/w3-a1-android-test-dedup` | #7944 | the remaining 120 failures | `71f850355b` (2026-12-30) |

## Verification Proofs

Results on the final head are in the pull request. Before the last merge of `goat2`, on `5aadeb48b9`:

- Without the library: 5,865 tests, 120 failed, all in files of #7944.
- With the library, compared test by test with `43961994af`: main task 413 to 405 failed, Compose task 30 to 23. Nothing new fails.

Together with #7944, on a local merge of `d47daefc28` and `71f850355b` that was not pushed: main task 4,946 tests, 0 failed, 22 skipped.
Compose task 596 tests, 0 failed. Threads list task with the library 315 tests, 0 failed. The merge resolved the four conflicts by
taking one side of each, and removed an import that two test files then had twice.

## Open Gaps

1. The last 120 tests are fixed by #7944. `goat2` is merged into it, its own foreground helper is replaced by `foregroundApplication()`,
   and its pull request has the results. This gap closes when it lands.
2. With the Rust library most of the suite was never a gate. 295 of the 405 failures share one cause: the library keeps its vault
   for the whole process and refuses the state folder of the next Robolectric test (`cloud_auth_ffi.rs`).
   `Beta22BotsAndNotesTest` never ends there, because the bot face animates without a stop.
3. Bot chat can load on by itself through a long run of empty pages since `bbc8bb6a7f`, which removed the stop with its
   Retry row. What the reader should see instead is a product decision.
4. After repeated failures a phone in front can wait up to 5 minutes for its next dial (`governor.rs`, and `bbc8bb6a7f` for the
   Android side). Beta .33 promised 8 s.
5. Inside an open remote thread, Fork on a message is still offered without `host_status.remoteSideChatFork`
   (`ThreadDetailScreen.kt`, `ThreadMessageActionSheet.kt`). This is older than the list entry fixed here.
