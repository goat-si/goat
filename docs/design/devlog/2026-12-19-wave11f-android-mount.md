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

## Not mountable on the trunk (what is missing)

- Work-log browser entry (RN `thread-work-log.tsx:1136`): the trunk feed model has no tool surface or tab on a tool
  call (`core/ThreadModels.kt` `ToolCallPayload` has no `toolSurface`/`tabId`), so a work-log row cannot know it is
  browser work.
- RN positions that need A3 or A1 code: the preview buttons belong inside RN's FloatingWorkingControl, which Android
  does not have (A3); dictation belongs inside the composer row (`ThreadComposerComponents.kt`, A3, not a hook file).
  Mount rows for these are in
  `2026-12-19-wave11f-android-parity4.md`.
- Live data: `GoatCoreClient` carries no browser, device, board, automation, history-search or transcription
  transport, so on a live (non-demo) client every surface stays hidden.

## Review round 1 fixes (Neon xhigh, two P1s)

- Dictation off-screen: the dictation binding reads and writes the shell's `ThreadDraftStore`
  (`Wave11FStoreVoiceDraftBinding`, RN `composerDraftsAtom`, `ThreadComposer.tsx:385-398`), so the draft revision
  survives leaving the thread and a dictation finished after returning is not judged stale. The owner key is scoped by
  environment and thread (RN `composerDraftKey`), the pill names the thread title, and dictation is disabled without a
  snapshot or while sending (RN `ThreadComposer.tsx:1157`). The app-root `GlobalVoiceInputControl` shows the edge pill
  after leaving. The pill clears the shell's 80 dp tab bar and new-thread button (164 dp). RN clears only the FAB
  (`EdgeDictationPill.tsx:68-71`) because RN Android has no tab bar.
- Board taps: outcome `#n`, Needs-you "Go to #n" and Activity rows jump inside the sheet (channel switch, scroll,
  200 ms highlight unless reduce motion, "This update is unavailable.", Back clears the jump first; RN
  `MobileBoardHost.tsx:39-97`, `MobileBoardTimeline.tsx:28-68`, `boardPresentation.ts:93-94`).

## Tests

- Acceptance (red on the trunk at the automation strip, green now):
  `app/src/testPreviewDebug/java/si/goat/mobile/wave11fmount/Wave11FMountRobolectricTest.kt` boots `MainActivity` in
  demo mode, opens the demo thread and finds every entry, opens Find and Board from Thread actions, opens both
  preview routes, starts dictation, leaves the thread, finds the edge pill above the new-thread button, returns,
  finishes and finds the transcript in the composer, and checks a non-Preview client gets no services. The dictation
  part was red before the fix (no pill on screen), and the pill bounds check was red at 88 dp.
  Like `DemoContactSheetTest` it pauses Robolectric's
  Choreographer: an open Material menu polls its position every frame, and unpaused each frame schedules the next at
  once, which ran the 512 MB test JVM out of memory (the trunk thread screen does the same with its attachment menu).
- JVM tests for the demo services and the surfaces' rules: `app/src/test/java/si/goat/mobile/wave11fmount/`.

## Verification

At `abf40d11596` (trunk `9983a66ffe4` merged; the devlog commit after it changes no code):

- `:app:testPreviewDebugUnitTest` 1485, `:app:testDevDebugUnitTest` 1484, `:app:testProductionDebugUnitTest` 1484
  tests, 0 failures, 0 errors, 6 skipped (trunk skips); `:app:assembleDebug` for dev, preview and production.
  On lidge the Dev Kotlin compile needs `--max-workers=1 -Pkotlin.daemon.jvmargs=-Xmx6g` (the hosted settings); at 4 GB
  it ran out of heap after the trunk merge.
- Independent review: Neon xhigh round 1 FAIL (two P1s above), round 2 PASS with no P0/P1. Its two P2s are fixed in
  `dd4a8a1b287` (pill clearance) and `abf40d11596` (demo history search indexed tool and approval rows).
- Light and Dark screenshots rendered headless (Robolectric, demo client) from the PR head.
- NOT RUN: emulator or device run (lidge has no emulator); live (non-demo) host, which has no transport for these
  surfaces yet.
