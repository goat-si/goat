# 2026-12-19 — Wave 11F-Android: mount every surface (N5-201)

## Goal

Parity pass 9 P0 N5-201: none of the six Wave 11F surfaces could be reached on any head. Mount them from the trunk
(`a29569620ca`) at RN's positions, each only when its source or service can serve it, with the Preview (demo) client
supplying sources so the demo shows them.

## What is mounted

| Surface | RN | Android |
|---|---|---|
| Automation strip | `ThreadDetailScreen.tsx:1456-1467` | below the thread header (`Wave11FAutomationStripSlot`) |
| Floating browser cards | `ThreadDetailScreen.tsx:1575`, `ThreadBrowserFloat.tsx` | top-end over the feed (`Wave11FFeedOverlays`), "Open live view" opens `ThreadBrowserPreview` with the tab |
| Device and browser preview buttons | `floating-working-control.tsx:237-241` | a row above the composer (`Wave11FPreviewChips`) |
| Find in thread, Board | `ThreadHeader.tsx:55-120` | "Thread actions" menu in the header; find bar over the feed; Board sheet with Manage live work |
| Dictation | `ThreadComposer.tsx:1152`, `ComposerDictationControl.tsx` | `VoiceInputBar` above the composer (`Wave11FDictationControl`) |
| `ThreadBrowserPreview`, `ThreadDevicePreview` | `Stack.tsx:905-924` | registered by passing the stream sources in `WorkspaceShell.kt` |

- Sources: `features/wave11f/Wave11FServices.kt` (`wave11fServicesFor`): `PreviewGoatCoreClient` gets demo services
  (`features/wave11f/preview/`, demo thread `thread-m3b` only); any other client gets none, so nothing shows and the
  two routes stay unregistered. A live transport fills these in when `GoatCoreClient` gains one.
- Other lanes' files (hook lines only, each marked `// Hook for Wave 11F (N5-201)`):
  `ui/features/thread/ThreadDetailScreen.kt` (A3: one state line, a `trailing` slot on the private header and its
  call, six mount lines) and `ui/workspace/WorkspaceShell.kt` (A1: the `registerWorkspaceDestinations` call passes the
  two sources, and `GlobalVoiceInputControl { ... }` wraps the navigation host so dictation has its app-root owner,
  edge pill and background handling, RN `App.tsx:474-518`). The A1 shell rewrite re-applies those lines if it lands
  second. The trunk merge at `9983a66ffe4` kept A12's `Box` and `ArtifactNoticeOverlay` inside that wrapper.

## What remains of N5-201 (not mountable on the trunk)

- Live hosts: `wave11fServicesFor` returns `Wave11FServices.None` for every client except Preview, so a live build shows
  none of the surfaces. `GoatCoreClient` needs a transport for each part of `features/wave11f/Wave11FServices.kt`:
  `RemoteBrowserSource` (live-view frames, tabs, control lease and release, input and emergency stop, RN
  `useGoat2LiveView.ts`), `DevicePreviewSource` (device list, host state, stream and input, RN
  `DevicePreviewRouteScreen.tsx`), and `Wave11FThreadServices`: `browserTabs`, `automationFeed` with
  `computerUseStop`, `board` (read, ack, post and plan writes, RN `useMobileBoard.ts`), and `historySearch`
  (RN `historySearch.ts`). `voiceTranscriber` stays null on Android as in RN (`native/voiceTranscription.ts:3-12`).
- Work-log live-view entry (RN `thread-work-log.tsx:1095-1140`): RN reads a running `screen_run` dynamic tool call's
  input and output (`parseScreenCellEntry`, `screenCellPresentation.ts:652`: `screenRun.targetKind`, `cellStatus`) and
  the source thread id. The trunk's `core/ThreadModels.kt` `ToolCallPayload` carries none of these fields.
- Board handoff: `features/threadboard/ThreadBoardHandoff.kt` is built but has no entry point. RN opens it from the
  GOAT Bot work sheet (`MobileBotWork.tsx:898-901`, the GOAT Bot lane's screen) and it needs a `BoardHandoffClient`
  over board peek (`readBoardPeek`, `useMobileBoard.ts:356-370`) and join (`join_thread` write, `useMobileBoard.ts:371-380`).
- RN positions that need A3 code: the preview buttons belong inside RN's FloatingWorkingControl, which Android does not
  have, and dictation belongs inside the composer row (`ThreadComposerComponents.kt`, not a hook file). Both are mounted
  next to the composer.

## Review round 1 fixes (Neon xhigh, two P1s)

- Dictation off-screen: the dictation binding reads and writes the shell's `ThreadDraftStore`
  (`Wave11FStoreVoiceDraftBinding`, RN `composerDraftsAtom`, `ThreadComposer.tsx:385-398`), so the draft revision
  survives leaving the thread and a dictation finished after returning is not judged stale. The owner key is scoped by
  environment and thread (RN `composerDraftKey`), the pill names the thread title, and dictation is disabled without a
  snapshot or while sending (RN `ThreadComposer.tsx:1157`). The app-root `GlobalVoiceInputControl` shows the edge pill
  after leaving (its position is in the parity pass 11 section).
- Board taps: outcome `#n`, Needs-you "Go to #n" and Activity rows jump inside the sheet (channel switch, scroll,
  200 ms highlight unless reduce motion, "This update is unavailable.", Back clears the jump first; RN
  `MobileBoardHost.tsx:39-97`, `MobileBoardTimeline.tsx:28-68`, `boardPresentation.ts:93-94`).

## Parity pass 11 (N12-201, N12-202, N12-203)

- N12-202: the pill follows RN `EdgeDictationPill.tsx:68-71` on every screen: `max(navigation bar inset, 16) + 16 +
  fabSize + 12` dp from the bottom, `fabSize` 56 (RN `androidControlSizing.ts:7` at scale 1; the native app has no base
  font size setting). That is 100 dp with no inset. At this position the pill covers the native New thread button on
  the Bots and Threads tabs. RN places that button at `right: 16, bottom: inset + 16` of its home layout
  (`AndroidHomeFab.shared.tsx` `androidHomeFabPosition`), 12 dp under the pill; the native shell puts it in the Material
  `Scaffold` `floatingActionButton` slot above the 80 dp `NavigationBar` (`ui/workspace/WorkspaceShell.kt`
  `floatingActionButton`/`bottomBar`, A1), so it sits 80 dp higher than RN's. The fix belongs to the shell's button and
  tab bar placement, not to the pill.
- N12-203: the thread's dictation is focused only while nothing covers it (RN `useIsFocused`,
  `useVoiceInputController.ts:42-50`): a form-sheet route over the thread, or a page pushed over the tablet home pane,
  unfocuses it, so the app-root pill shows above everything (`wave11fNavigationFocused`). Form sheets draw in the same
  Compose tree under the pill.
- N12-201: this PR's `WorkspaceShell.kt` lines are the two imports (lines 3-4), the
  `registerWorkspaceDestinations(...)` call with the two sources (190-191) and the `GlobalVoiceInputControl {` opening
  and closing lines (210-211, 325). A1's trunk merge keeps one pill, this one, and these sources.

## Tests

- Acceptance (red on the trunk at the automation strip, green now):
  `app/src/testPreviewDebug/java/si/goat/mobile/wave11fmount/Wave11FMountRobolectricTest.kt` boots `MainActivity` in
  demo mode, opens the demo thread and finds every entry, opens Find and Board from Thread actions, opens both
  preview routes, starts dictation, leaves the thread, finds the edge pill above the new-thread button, returns,
  finishes and finds the transcript in the composer, and checks a non-Preview client gets no services. The dictation
  part was red before the fix (no pill on screen), and the form-sheet step was red before N12-203.
  Like `DemoContactSheetTest` it pauses Robolectric's
  Choreographer: an open Material menu polls its position every frame, and unpaused each frame schedules the next at
  once, which ran the 512 MB test JVM out of memory (the trunk thread screen does the same with its attachment menu).
- JVM tests for the demo services and the surfaces' rules: `app/src/test/java/si/goat/mobile/wave11fmount/`.

## Verification

At `b6d667e798f` (trunk `3c84d376a02` merged cleanly; the devlog commit after it changes no code), with `CI=true` and
`-Pkotlin.daemon.jvmargs=-Xmx6g`:

- `:app:testPreviewDebugUnitTest` 1487, `:app:testDevDebugUnitTest` 1486, `:app:testProductionDebugUnitTest` 1486
  tests, 0 failures, 0 errors, 6 skipped (trunk skips); `:app:assembleDebug` for dev, preview and production.
  With the 6 GB Kotlin daemon (the hosted setting) the whole gate runs in one call; at the 4 GB default the Dev compile
  ran out of heap after the trunk merge.
- Independent review: Neon xhigh round 1 FAIL (two P1s above), round 2 PASS with no P0/P1. Its two P2s are fixed in
  `dd4a8a1b287` (pill clearance, replaced by RN's offset in parity pass 11) and `abf40d11596` (demo history search indexed tool and approval rows).
- Light and Dark screenshots rendered headless (Robolectric, demo client) from the PR head.
- NOT RUN: emulator or device run (lidge has no emulator); live (non-demo) host, which has no transport for these
  surfaces yet.
