# Android Perf Wave 2 — Background Wake Guard, BotFace 60s Idle Rest, and Feed Row Isolation

## Goal
Eliminate unnecessary Android background socket dialing, idle BotFace frame churn, and full-feed recompositions on store updates while maintaining strict zero-file overlap with sibling parallel Android lanes (`PAIRING-OFFLINE-PARITY`, Android OAuth, and Android Wave 1).

## Scope Coordination
- Baseline: `origin/goat2` at `2123945b07` (2026-12-29).
- In-scope items on `feat/android-battery-cpu-parity-and-qr-recovery`:
  - **G. Background Wake Guard & Power-Save Parity:**
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveGoatCoreClientHostConnector.kt`
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/app/GoatBackgroundSyncWorker.kt`
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/app/GoatAndroidLifecycleDriver.kt`
  - **I. Bot Face 60s Idle Rest (iOS #7744 parity):**
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/face/BotFaceMotion.kt`
  - **J. Feed Row Per-Item Recomposition Isolation:**
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/detail/ThreadFeedList.kt`
- **Dropped for zero-overlap coordination:** Per origin coordinator directive (`GOAT2GOAT` / `PAIRING-OFFLINE-PARITY` lane ownership), items **H** (`LivePairingHost.kt`), **K** (`PairingScanCard.kt`, `LiveQRScannerView.kt`, `QrCameraSession.kt`), and **L** (`ThreadsRowMetaComponents.kt`) were reverted cleanly and handed off to `PAIRING-OFFLINE-PARITY`.

## Baseline & Audit Findings
- **G (Background Wake & Power Saver):**
  - `LiveGoatCoreClientHostConnector.startStartupDialing()` (`LiveGoatCoreClientHostConnector.kt:96`) unconditionally called `readAndDialSavedHosts()`, dialing up to 4 hosts immediately even when the 15-minute `GoatBackgroundSyncWorker` (`JobService`) woke the process in `ProcessAppState.BACKGROUND` for widget/notification maintenance.
  - `GoatAndroidLifecycleDriver` (`GoatAndroidLifecycleDriver.kt:158`) did not track `PowerManager.isPowerSaveMode` or observe `PowerManager.ACTION_POWER_SAVE_MODE_CHANGED`, and `GoatBackgroundSyncScheduler.schedulePeriodicSync` (`GoatBackgroundSyncWorker.kt:168`) always used a 15-minute period even in Power Saver (unlike iOS #7744 / `BackgroundAppRefreshCoordinator`'s 30-minute Low Power interval).
- **I (Bot Face Idle Rest):**
  - `BotFaceMotion.kt:139-144` ran `withFrameNanos(::onFrame)` + engine rest wakeups indefinitely in `BotFaceState.IDLE`, never entering the iOS #7744 (`BotFaceMotionView.swift:40, 151-161`) 60-second idle rest (`quiet >= 60_000 ms` at the still rest frame -> infinite rest until touch or wish/news).
- **J (Feed Row Recomposition Churn):**
  - `ThreadFeedList.kt:190-194, 233` collected all four `revisionFlow`s (`TurnItemRichMetadataStore`, `TurnItemLazyDetailStore`, `DeferredFoldStatusStore`, `FeedRowFactsStore`) at the list root, summed them into `storeRevision`, and passed `storeRevision` into every visible `ThreadFeedRowView`, forcing full-list recomposition whenever any single item updated.

## Decisions
- **G:** Keep persisted host hydration + hot-shell cache painting active on background wakes so UI/widget metadata stays warm, while gating automatic startup dialing on `isVisible() && lifecycleDriver.isForeground` (with deferred one-shot foreground resume dialing) and limiting Power Saver startup auto-dialing to the primary active host while preserving explicit user reconnect/refresh and never redialling user-disconnected/revoked hosts on `refreshWorkspace()`. Trade-off: on a cold background start with an unregistered FCM token, push registration waits for foreground or an explicit notification-action connection (`withConnectionForAnswer`) rather than unconditionally dialing all hosts in the background. Observe `ACTION_POWER_SAVE_MODE_CHANGED` in `GoatAndroidLifecycleDriver` and switch periodic background sync between 15 min (normal) and 30 min (Power Saver), skipping non-essential subscription widget updates in Power Saver while still cancelling stale ongoing notifications.
- **I:** Port iOS #7744's 60-second `IDLE` rest rule to `BotFaceMotion`: track `quietMs` since last motion grant/wish change/touch/input, and when `state == BotFaceState.IDLE`, `quietMs >= 60_000.0`, no active touch/hold, `step.nextWakeMs > 0`, and `engine.frame()` matches `restFrameProvider(rig, IDLE)`, suspend on `inputs.receive()` with zero frame callbacks or timeout timers until touch, `wakeUp()`, or wish/state change. Keep `restFrameProvider` injectable on `BotFaceMotion` so existing trailing-lambda test constructors remain source-compatible.
- **J:** Remove `storeRevision` from `ThreadFeedList` and `ThreadFeedRowView`; scope store observation per row/item in `ThreadFeedList` via `rememberScopedStoreValue` / `rememberScopedMediaRevision` (`key(*keys)` + `flow.map { read() }.distinctUntilChanged().collectAsStateWithLifecycle(...)`) so `ThreadFeedList` and `Message`/`RunFold`/`ErrorRow`/non-facts rows no longer recompose on unrelated store updates (note: `ThreadWorkLogRows.kt:150` `ThreadWorkActivityRow` still reads `FeedRowFactsStore.revisionFlow` directly and is left untouched outside this PR's write scope).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/android-battery-cpu-parity-and-qr-recovery` | Android Perf Wave 2 lane | G + I + J + tests + devlog | see PR HEAD |

## Verification Proofs
- Targeted unit/Robolectric suite (`AndroidPerfWave2BatteryAndCpuTest` [9 tests], `BotFaceMotionTest` [24], `BotFaceComposeTest` [12], `GoatAndroidLifecycleDriverTest` [6], `Beta20AppLinksBgSyncWidgetFoldTest` [8], `Beta19ProdOverridesSettingsTest` [12], `Beta18iOSParityBoardLiveQaNestedTest` [7], `Beta21FeedForkApprovalsMediaGenTest` [19]): 97 tests run, 0 skipped, 0 failed (`BUILD SUCCESSFUL`).
- Headless Light + Dark Compose/Robolectric evidence (`AndroidPerfWave2RenderTest` via `:app:contactSheetPreviewDebug`): 1 test run, 0 skipped, 0 failed (`BUILD SUCCESSFUL`), producing `headless-android-perf-wave2-light.png` and `headless-android-perf-wave2-dark.png`.
- `pnpm check:ratchets`: PASS (`android-kotlin-file-lines-over-800: 0 / 0`, `android-prod-java-util-base64: 0 / 0`, `android-prod-reflection: 0 / 0`).
- `NOT RUN:` Full `:app:testDebugUnitTest` across all 4 flavors, physical Android device / `goat-dev` emulator battery profiler run (mAh/CPU profiler).

## Open Gaps
- Measure real physical Android device CPU/wake delta under Android Studio Energy Profiler post-merge.
- Power Saver startup limit is scoped to `LiveGoatCoreClientHostConnector.readAndDialSavedHosts()`; `LiveGoatCoreClientReconnect.retryOfflineHostsImmediately("foreground")` (`LiveGoatCoreClientReconnect.kt:709`) does not yet gate on Power Saver (outside this PR's write scope).
- `BotFaceMotion` wakes on direct face touch, `wakeUp()`, `cues.lookAt`, and `BotFaceWish` state/size changes; window-wide touch watch (`BotFaceHandWatch`) and unchanged-state message `facts` wakeups remain a follow-up outside `BotFaceMotion.kt`.
