# 2026-12-19 — Wave 11F-Android: RN parity pass 4 follow-up

## Goal

Close the Wave 11F rows of RN vs native Android parity pass 4 (coordinator, trunk `77e359b447`): N5-203..N5-210 in
code, one commit per row with red-first tests, and N5-201 as mount lines for the lanes that own the thread screen
(A3) and the shell (A1), which this lane does not edit.

## Baseline

- Branch `goat2_wave11f_android_parity4`, cut from `origin/goat2_native_android_trunk` `24a069cba7c`; PR against
  the trunk.
- Behavior truth: RN `apps/mobile/src` (identical to `origin/goat2` `deab308d6b` per the audit). Look: the iOS trunk
  shapes already in these files; lane A4's shared components (#6577) are not merged, so nothing depends on them.

## Rows

| Row | Commit | Change |
|---|---|---|
| N5-204 (P0) | `ed20823db67` | Voice: `Stop and send` while recording (commit transcript, then send once); the mic hides when no transcriber exists, as RN Android does |
| N5-203 (P0) | `fc10c4bd484` | `ThreadBrowserPreview` carries `tabId` and `surface` (links `?tabId=`, `?surface=desktop`) into the browser view model. Hook in A1's `GoatRoute.kt` and `GoatLinkMatcher.kt`, marked `// Hook for Wave 11F` |
| N5-207 (P1) | `19c15e64dc5` | Find bar: focus on open, `placeholder` parameter, reveal once per settled query when matches exist (also after Load older), none when opened on a history hit, no inline clear button, `Search history` label |
| N5-208 (P1) | `8d6e355b30f` | Process-wide dictation registry and `GlobalVoiceInputControl` with the edge dictation pill |
| N5-206 (P1) | `4e6b4de8913` | Board handoff (Handoff details, Join board confirmation, Open thread) and the board sheet's loading and remote failure states with Try again |
| N5-210 (P2) | `16822c5f3ba` | Hold disabled on a board that is not writable; Release control disabled while a release, address open or Stop is in flight |
| N5-205 (P1) | `2ab2e03b963` | `ThreadDevicePreview` carries `deviceKey` (RN's `[hostId, deviceId]` JSON); device-list load failure with Retry |
| N5-209 (P2) | `3854fcf5fa6` | All Wave 11F copy moved to `res/values*/strings_w11f_*.xml`, generated from RN's catalogs in the eight app locales by `apps/mobile-android/scripts/w11f_strings.py` (refuses strings RN lacks). RN copy that RN never translates goes to `*_en_only.xml` (values only, checked verbatim against the cited RN file). Invented strings removed (e.g. "Dictate into composer", "Remote browser frame", "Opening address", "on remote host"). Models return `Wave11FText` (resource or host text) |

## Decisions

- N5-208: Live Voice (RN `LiveOrb.tsx`, `LiveCallSheet.tsx`, `LiveDock`) is not ported: it needs a realtime call
  transport Android does not have. Nothing is stubbed; the components stay listed here as open.
- N5-209: strings that RN shows but never wraps in `gt()` (some accessibility labels, `packages/client-runtime` voice
  messages, `useMobileBoard.ts` client errors) stay English in every locale, as in RN.
- Workers: four Gemini Neon (high) slices for the rows, three for N5-209 by area; the lead wrote the string tool,
  `Wave11FText`, the board client-error resources and the mount lines.

## N5-201: mounts for lanes A1 and A3 (Wave 11F does not edit their files)

Each line uses the composables and parameters as they exist on this branch (placeholders in angle brackets are the
owning lane's values). "Needs" names what must exist first; where a client has no Android binding yet, the mount
waits for it (no placeholder clients). The pill and find mounts need nothing else and can land now.

| RN entry point | Owner and file | One-line mount (composable call and parameters) | Needs |
|---|---|---|---|
| Header overflow "Find in thread" (RN `ThreadHeader.tsx:62-76`), overlay over the feed (RN `ThreadDetailScreen.tsx:1543-1557`, `ConversationFind.tsx:59-77`) | A3, `ui/features/thread/ThreadDetailScreen.kt`, inside the feed `Box(Modifier.weight(1f))` (line 225) | `if (findOpen) ConversationFindBar(entries = findEntries, hasOlderHistory = false, onRevealMatch = { m -> state.items.indexOfFirst { it.id == m.entryId }.takeIf { it >= 0 }?.let { i -> uiScope.launch { listState.animateScrollToItem(i) } } }, onClose = { findOpen = false }, modifier = Modifier.align(Alignment.TopCenter), openId = findOpenId)` with `val findEntries = remember(state.items) { state.items.asReversed().filter { (it.kind == ThreadMessageKind.USER \|\| it.kind == ThreadMessageKind.ASSISTANT) && it.body.isNotEmpty() }.map { ConversationFindEntry(it.id, it.body) } }` (`uiScope` is the screen's `rememberCoroutineScope()`, line 101); the overflow item sets `findOpen = true; findOpenId++` | Nothing: reads only the loaded thread items |
| Search history from the find bar (RN `ConversationFind.tsx:62,78-96`, `HistorySearchSheet.tsx`; pass 6 N7-403) | A3, the same `ConversationFindBar` call | add `threadId = threadId, historySearchClient = <HistorySearchClient>, onOpenHistoryHit = { hit, query -> <jump to the message in this thread, loading older history, or navigate to hit's thread> }`; Search history shows only when both are given and the thread is not on a remote machine | A `HistorySearchClient` over the host history search (`goat2.history.search`): none on Android yet |
| Dictation in the composer (RN `VoiceInputProvider.tsx:178-207`, `useVoiceInputController.ts:42-88`, `ThreadComposer.tsx:385-398,1152-1178`, `ComposerDictationControl.tsx:438-455`) | A3, `ui/features/thread/ThreadComposerComponents.kt`, `ThreadComposerBar` (line 183), beside the send button | `VoiceInputBar(ownerKey = "thread:$threadId", draft = draftBinding, onSend = onSend, transcriber = defaultVoiceTranscriber(), label = threadTitle, showIdleSend = false, isFocused = composerFocused)` (`showIdleSend = false`: the composer keeps its own Send; `onSend` serves only Stop and send; active session ownership lives in the hoisted `GlobalVoiceInputRegistry` provided by `GlobalVoiceInputControl`, not a per-thread `VoiceInputViewModel`, so back navigation keeps recording for `EdgeDictationPill`) | A3 implements `VoiceDraftBinding` (`capture()`/`commit(text, caret)`) over the hoisted `ThreadDraftStore` so off-screen pill finish commits into the owning thread draft (pass `unregisterDraftOnDispose = true` for ephemeral composers). `defaultVoiceTranscriber()` is null on Android (RN `native/voiceTranscription.ts:3-12`), so with `showIdleSend = false` the idle bar renders nothing, as RN Android hides the mic |
| Edge dictation pill at the app root (RN `App.tsx:447-482`, `GlobalVoiceInputControl.tsx:33-72`) | A1, `ui/workspace/WorkspaceShell.kt`, around `GoatNavigationHost` (line 205) | `GlobalVoiceInputControl { GoatNavigationHost(navigator = navigator, modifier = modifier) { ... } }` | Nothing; it shows only while a dictation owned by an unfocused composer is active |
| Header overflow "Board" (RN `ThreadHeader.tsx:55-59`, `lib/threadBoardEntry`, `MobileBoardHost.tsx:24`) | A3, `ThreadDetailScreen.kt`, sibling of the feed | `if (boardOpen) ThreadBoardSheet(viewModel = boardViewModel, onDismiss = { boardOpen = false }, onOpenEvent = { seq -> /* scroll the feed to seq */ })` with `boardViewModel = viewModel(key = "board:$threadId") { ThreadBoardViewModel(client = <ThreadBoardClient>, boardId = <board id>, canWrite = <can operate thread>, threadId = threadId) }`; the menu item shows only while the thread's board is available | A `ThreadBoardClient` over the core client (board read, ack, post, plan): none on Android yet |
| "Manage live work" under Quick steer (RN `MobileBoardHost.tsx:149-151`, `MobileBoardRescue.tsx:15-90`; pass 6 N7-402) | A3, the same `ThreadBoardSheet` call | add `rescueClient = <BoardRescueClient>, onOpenThread = { threadId -> navigator.navigate(GoatRoute.Thread(...)) }` and feed live runs and permissions with `boardViewModel.applyRescueContext(activeRunIds, forceStopAllowed, threadForceStopSupported)`; the section hides without a client | A `BoardRescueClient` (stop = interrupt turn, force stop): none on Android yet |
| Bot work "Board" handoff (RN `MobileBotWork.tsx:900`) | Bots lane (A2) bot work sheet | `ThreadBoardHandoff(viewModel = handoffViewModel, onBack = { board = null }, onOpenThread = { env, id -> navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(env, id)))) })` with `ThreadBoardHandoffViewModel(client = <BoardHandoffClient>, environmentId, boardThreadId = routineThreadId, boardTitle = botName, threadId = workerThreadId, canOperate = canUpdate)` | A `BoardHandoffClient` (peek, join): none on Android yet |
| Computer-use strip below the thread header, above the feed (RN `ThreadDetailScreen.tsx:1456-1467`, `MobileAutomationStrip.tsx:176-254`) | A3, `ThreadDetailScreen.kt`, below `ThreadDetailHeader` (line 200) and above the feed `Box(Modifier.weight(1f))` (line 225) | `RemoteBrowserAutomationStrip(environmentId = envId, feed = <automation feed entries>, supportsStop = <host advertises computer-use stop>, viewModel = viewModel(key = "automation:$threadId") { AutomationStripViewModel(<ComputerUseStopClient>) }, threadId = threadId, machine = <remote machine or null>)` | The thread's automation feed and a `ComputerUseStopClient`: none on Android yet |
| Device preview from the header and work log (RN `ThreadDetailScreen.tsx:342-345`, `thread-inspector-preview.tsx:62`) | A3, `ThreadDetailScreen.kt` | `if (navigator.canOpen(GoatRouteName.ThreadDevicePreview)) navigator.navigate(GoatRoute.ThreadDevicePreview(GoatThreadRef(envId, threadId), deviceKey = key?.toRouteKey()))` | The route opens only once the shell passes a `DevicePreviewSource` (next row) |
| Browser preview from the header and work log (RN `ThreadDetailScreen.tsx:355-361`, `thread-work-log.tsx:1136`) | A3, `ThreadDetailScreen.kt` | `if (navigator.canOpen(GoatRouteName.ThreadBrowserPreview)) navigator.navigate(GoatRoute.ThreadBrowserPreview(GoatThreadRef(envId, threadId), tabId = tabId))` (`surface = RemoteBrowserSurface.DESKTOP` for the desktop live view) | As below |
| Route registration | A1, `WorkspaceShell.kt:186` | `registerWorkspaceDestinations(coreClient, draftStore, isPreviewDemoActive, remoteBrowserSource = <source>, devicePreviewSource = <source>) { selectedThreadId }` | A `RemoteBrowserSource` and `DevicePreviewSource` backed by a host transport: `GoatCoreClient` has none on Android yet |

## Verification

- Code head `81944ad10f0` on lidge (JDK 17, `--no-daemon --max-workers=4`): `:app:testPreviewDebugUnitTest`,
  `:app:testDevDebugUnitTest`, `:app:testProductionDebugUnitTest` 698 tests each, 0 failures, 1 skipped (a trunk test);
  `:app:assembleDebug` built the three APKs. Running all three test flavors and assembleDebug in one Gradle call ran
  the Kotlin compiler out of memory on `MediaStudioScreen` (not a Wave 11F file); two calls pass.
- Red-first: each row's `parity4/Wave11FParity4N520xTest.kt` failed before its fix (compile failure for N5-204 and
  N5-208's new API; assertion failures for the others). N5-207 and parts of N5-206/N5-209 assert on source text where a
  Compose test harness would be needed (review P2, fix forward).
- Review (Codex GPT-6.1 Terra xhigh): round 1 FAIL with two N5-208 P1s (pill not mounted, Live Voice missing), both
  answered on scope (the coordinator assigned shell mounts to A1 via this table and Live Voice to "hide and list");
  round 2 PASS at `1ef582feaaf`. Fix forward (P2): find keeps the selected match by index where RN keys it by entry
  and occurrence (`ConversationFindBar.tsx:86-99`); source-text tests.
- Evidence: headless Robolectric renders, Light and Dark, uploaded to the PR from its head.

NOT RUN: Android emulator or device (no emulator on lidge); live host E2E (no Android transport for these surfaces).
