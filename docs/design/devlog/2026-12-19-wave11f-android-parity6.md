# 2026-12-19 — Wave 11F-Android: RN parity pass 6 follow-up

## Goal

Close the Wave 11F rows of RN vs native Android parity pass 6 (coordinator, audited at #6628 `4dec8e9a98`): N7-402,
N7-403 (which also covers the pass-4 review's fix-forward on find selection), N7-404 and N7-405. One commit per row,
red-first tests in `apps/mobile-android/app/src/test/java/si/goat/mobile/parity6/`.

## Baseline

- Branch `goat2_wave11f_android_parity6`, cut from `origin/goat2_native_android_trunk` `d540490afbb` (includes #6628).
- lidge also runs Nightly CI: every Gradle call waited for load per core under 1.5, ran through the shared lock with
  `--no-daemon`, and no daemon was stopped.

## Rows

| Row | Commit | Change |
|---|---|---|
| N7-405 (P2) | `d89ba0c497e` | Dictation belongs to the process-wide `GlobalVoiceInputRegistry` (RN `VoiceInputProvider.tsx`): a composer is a view (`VoiceComposerController`), leaving a thread keeps recording and the edge pill can finish, cancel or retry; finishing commits into the owning draft while it is registered, else RN's stale rules. Mount table: the computer-use strip goes below the header above the feed; the dictation row uses the hoisted owner |
| N7-402 (P1) | `7a7a6758108` | Board "Manage live work" under Quick steer (RN `MobileBoardRescue.tsx`): per active member Open thread, Stop, Force stop behind RN's confirmation, failure alerts; new `BoardRescueClient` |
| N7-404 (P1) | `62ef4a1b612` | Device options: Reload stream, Check device tool versions, Device tool versions, Retry {label} per failed host; shake toggles fullscreen controls (accelerometer listener only while resumed, focused and fullscreen); the empty-list auto-close waits for focus |
| N7-403 (P1) | `960328aed68` | Find keeps the selected match by (query, entryId, occurrence) (RN `ConversationFindBar.tsx:86-100`); native `HistorySearchSheet` (This thread or chat, Subtree, All chats; debounce, stale-result guard, loading, empty, error); new `HistorySearchClient` |

## Review

Codex GPT-6.1 Terra xhigh, round 1 FAIL:
- P1 N7-404, fixed red-first: the registered device preview counted as focused under a sheet, so the empty-list close
  and the shake listener could act beneath it. Focus is now "this stack entry is on top" (`isGoatEntryOnTop`, wired in
  `WorkspaceDestinations.kt`), RN `useIsFocused`.
- P1 N7-402 and N7-403 "no production client or caller": answered on scope. Android has no host binding for board
  rescue or history search, and the thread screen belongs to lane A3; both clients and their mounts are rows in the
  N5-201 table (`2026-12-19-wave11f-android-parity4.md`).
- P2 fixed: Search history shows only when the host screen can open a hit (`historySearchClientFor`); a new `onSend`
  lambda on recomposition no longer recreates the composer controller and drops a pending Stop and send.
- P2 open: `GlobalVoiceInputControl` does not call the registry's `dispose()` when the root leaves composition. Doing
  so on every root disposal would also end dictation on an activity recreation; it needs the app-root owner (A1).
- Round 2 PASS (scope answer accepted). Its P2 on Stop and send calling a callback captured at the tap is fixed: the
  button now calls the controller's send, which reads the latest callback after transcription. Open P2: a new
  `draft` binding or `label` still recreates the composer controller and drops a pending Stop and send; callers must
  remember the binding (the mount table row does).
- The new Compose test runs on SDK 35 in its own Robolectric sandbox: on SDK 34 it bound Compose's main dispatcher
  first and broke 22 later Compose tests in the same JVM (as the A1 devlog describes).

## Trunk merges and pass 7

- Merged the trunk at `5b208e2c0e6` (A7 pull requests, 12F2 Settings; conflict only in the imports of
  `ui/workspace/WorkspaceDestinations.kt`, resolved by keeping A7's `registerPullRequestDestinations` and 12F2's
  `registerSettingsSuite` and `registerGoatBot` beside the Wave 11F registrations) and then `866c382c38c` (clean).
  The legacy `register(GoatRouteName.PullRequests)` is gone (pass 7 N8-502); `WorkspaceDestinationsUniqueRegistrationTest`
  passes unchanged: the Wave 11F preview routes are in its "thread and previews" lane, and its union check passes no
  stream sources, so they stay closed there (registration with sources is covered by `Wave11FNavigatorRegistrationTest`).
- Pass 7 N8-401 (P2): `ThreadBoardSheet`/`ThreadBoardBody` take a nullable `onOpenThread`; "Manage live work" shows only
  when the host can open a thread (RN `MobileBoardRescue.tsx:54-63`), red-first `parity6/Wave11FParity6N8401Test.kt`.
- The hosted "Native Android build and tests" job ran the Kotlin compiler out of memory on the trunk merge, the same
  failure as the trunk's own run at `866c382c38c` (`compileProductionDebugKotlin`, A7's `PullRequestListUiState`);
  the local gate runs the flavors in two Gradle calls for the same reason.

## Verification

- Code head after the review fixes (incl. the round-2 P2 fix), on lidge (JDK 17, `--no-daemon --max-workers=4`): `:app:testPreviewDebugUnitTest`,
  `:app:testDevDebugUnitTest`, `:app:testProductionDebugUnitTest` 786 tests each, 0 failures, 1 skipped (a trunk test);
  `:app:assembleDebug` built the three APKs (two Gradle calls; one call runs the Kotlin compiler out of memory).
- Evidence: headless Robolectric renders, Light and Dark, uploaded to the PR from its head.

NOT RUN: Android emulator or device (none on lidge); live host E2E (no Android transport for these surfaces).
