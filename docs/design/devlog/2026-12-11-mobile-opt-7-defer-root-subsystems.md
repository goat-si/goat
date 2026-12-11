# Mobile Opt 7: defer four heavy root subsystems off Frame 0

## Goal

`App.tsx` mounts the hardware keyboard command provider, app-wide voice input, the incoming share provider and the
interrupted memory restore notice on every launch. Each one imported its heavy half statically: the command palette
and copy toast, the recorder (`expo-audio`, `expo-keep-awake`, transcribers, audio session), share ingestion
(`expo-sharing`, `expo-crypto`, the inbox, its storage, the attachment copy) and the Memory client. This slice loads
each heavy half on first use and keeps the shells, their state and their context values in place.

## Baseline & Audit Evidence

Baseline `23d6cb34ca` (goat2, 2026-12-11). TypeScript-only machine (macbookair); no cargo, Xcode or simulator.

Observed with the extended `src/startupModuleGraph.test.ts` on the baseline sources (failure messages print the first
import chain):

| Guard | Chain on `23d6cb34ca` |
|---|---|
| `CommandPalette.tsx` | `App.tsx -> Stack.tsx -> HardwareKeyboardCommandProvider.tsx -> CommandPalette.tsx` |
| `GitActionProgressOverlay.tsx` | `... HardwareKeyboardCommandProvider.tsx -> GitActionProgressOverlay.tsx` |
| `voiceInputSession.ts`, `expo-keep-awake` | `App.tsx -> VoiceInputProvider.tsx -> ...` |
| `ComposerDictationControl.tsx` | `App.tsx -> GlobalVoiceInputControl.tsx -> ComposerDictationControl.tsx` |
| `incoming-share-inbox.ts`, `expo-sharing` | `App.tsx -> IncomingShareProvider.tsx -> ...` |
| `Goat2Memory.ts` | `App.tsx -> AppProviders.tsx -> InterruptedMemoryUndoNotice.tsx -> Goat2Memory.ts` |
| `expo-audio` importers | `VoiceInputProvider.tsx` and `lib/audioSession.ts` |
| `composerImages.ts` importers | `IncomingShareProvider.tsx` and four composer modules (below) |

Observed (all startup importers, recorded by the walker): `expo-audio` also starts through `lib/audioSession.ts`
(`WorkspaceRootScreen -> LibraryTabScreen -> artifacts/ArtifactsBrowser -> goat-bot/GoatBotMarkdown ->
files/FileMarkdownPreview -> VideoPreviewModal.ios -> lib/audioSession.ts`, and `MediaVideoPlayer.tsx`), and
`composerImages.ts` through `state/composerCameraRecovery.ts` (called while `App.tsx` initializes),
`lib/composerContextClipboard.ts`, `state/composer-attachment-uploads.ts` and `lib/attachmentUpload.ts`.

## Decisions

- `HardwareKeyboardCommandProvider.tsx` requires `CommandPalette` only while the palette is open,
  `GitActionProgressOverlay` only while copy feedback is not idle (the toast's `FadeOut` still runs when it
  unmounts), and `lib/copyThreadReference` inside the copy command. Each module is cached in a module variable and
  rendered through `deferredScreen` (`features/layout/deferredRouteScreen.tsx`), so component identity is stable.
  `createElement(load(), props)` at the call site made the React Compiler bail out ("Cannot access refs during
  render") because the props held a ref or a callback that reads refs; JSX on a module-level wrapper compiles.
- `features/voice-input/voiceInputRuntime.ts` holds the recorder options, the recorder, the `VoiceInputSession` with
  its transcribers, permission, audio session and file deletion (moved verbatim), plus `readBoundedVoiceAudioBytes`,
  `configureVoiceRecordingAudioSession` and the keep-awake calls. `VoiceInputProvider.tsx` keeps state, metering,
  availability and the grant watch, and hands composers `createDeferredVoiceInputSession`: the first `start()`
  requires the runtime synchronously (no window where a stop or cancel could race a pending load); `cancel`,
  `retry`, stop, background and grant cancel do nothing before that, since nothing records yet.
- `getNativeShowcaseScene()` is required only when `EXPO_PUBLIC_SHOWCASE === "1"`, the flag every showcase path uses.
- `features/voice-input/EdgeDictationPill.tsx` holds the edge pill (moved verbatim); `GlobalVoiceInputControl`
  requires it only while dictation is visible there.
- `features/sharing/incomingShareRuntime.ts` holds the native payload reader, the file helpers and the shared
  `incomingShareInbox` singleton (moved verbatim). `IncomingShareProvider.tsx` runs its first check in a
  `setTimeout(..., 0)` after mount; the AppState `active` refresh, `refresh()` and consume/reserve/release load the
  runtime on demand. `pendingShare` starts `null`; **`isLoading` stays `true` until the first check settles**
  (the brief asked for `false`): `NewTaskDraftScreen.tsx:332` reads `!isLoading` with no draft as "share
  unavailable", so a share opened at launch would flash that error.
- `InterruptedMemoryUndoNotice.tsx` loads `./Goat2Memory` with a literal `import()` inside `runBackgroundUndo`,
  which only `BackgroundMemoryUndo`'s effect calls (the brief asked for `require`): the function is already async,
  a load failure takes the existing "restore interrupted" path, and `SettingsMemoryRouteScreen.goat2.test.tsx`
  replaces the module with `vi.doMock`, which a native `require` in vitest bypasses. Metro resolves the literal
  path; `measure-startup-modules.mts` and the guard both count it as deferred.
- Every `require`/`import()` path is a string literal.
- Scope: `expo-audio` and `composerImages.ts` stay on app start through files outside this lane (`artifacts/` and
  `goat-bot/` are owned elsewhere; `lib/audioSession.ts` is synchronous and its tests stub `expo-audio` with
  `vi.mock`; `composerCameraRecovery` runs at launch on purpose). Their guards pin the known startup importers, so
  voice input and incoming share cannot become importers again; they fail on the baseline.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `mobile-opt-7-defer-root-subsystems` | Mobile-Opt-7 lead (Opus 5.5) | all of the above | see the PR head (2026-12-11) |
| review (shared worktree, read-only) | Codex `gpt-6.1-terra` high | review | READY on `db8c514a21`, no P0/P1 (2026-12-11) |

## Verification Proofs

RED before GREEN (observed): `7a1c614f95` (guard only) fails the 10 new tests on the baseline sources (10 failed, 10
passed); with the slice, 20 of 20 pass.

`expo export --platform ios --no-bytecode --no-minify --source-maps`, then
`node scripts/measure-startup-modules.mts <export> --root apps/mobile/src/App.tsx` (observed, static count):

| Metric | `23d6cb34ca` | after `db8c514a21` | Change |
|---|---|---|---|
| Modules run when the App root loads | 4,581 | 4,560 | -21 |
| Their code (unminified bytes) | 33,070,887 | 32,891,735 | -179,152 (-0.54%) |
| `apps/mobile` modules among them | 846 | 832 | -14 (-165,480 bytes) |
| Modules in the bundle | 6,290 | 6,293 | +3 (the new runtime and pill modules) |
| JS bundle bytes | 50,706,269 | 50,712,833 | +6,564 |

Against #5191's recorded 4,580 modules / 33,034,251 bytes: -20 modules, -142,516 bytes (the baseline moved by +1
module, +36,636 bytes in the two commits since). The other 7 modules (13,672 bytes) that left app start are
third-party (`expo-sharing`, `expo-keep-awake` and their helpers). The gain is small because `expo-audio`,
`composerImages` and most of what the four subsystems import also start through other modules (Open Gaps).

Gates on `db8c514a21` (observed, macbookair):

- `pnpm --filter @goat/mobile test` (`pnpm test` in `apps/mobile`, nothing else running): 929 files, 8,685 passed,
  1 failed, 1 skipped. The failure is `hermesRuntimeSafety.test.ts` timing out at its 120 s limit under full-suite load;
  the baseline `23d6cb34ca` fails identically in the same full run on this machine (8,670 passed, 1 failed), and the
  file passes alone on the head (4 tests, ~22 s). `startupModuleGraph` (20), `reactCompilerCoverage`, `freezeGuard`,
  `VoiceInputProvider`, `SettingsMemoryRouteScreen.goat2` (16, three repeated runs of the settings folder) and
  `splash-screen-coordinator` pass. An earlier full run with an iOS export alongside also showed a
  `ThreadFeed.render-isolation` render count of 3 for 2; it passes alone and in the clean run.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 problems),
  `python3 scripts/v1-lift.py --check` (0 problems), `node scripts/check-discipline.ts 23d6cb34ca HEAD` (0 findings):
  all exit 0.

Review: one Codex `gpt-6.1-terra` (high) round on `db8c514a21`: READY, no P0/P1 and no substantiated P2/P3. It found
no GOAT 1 parity gap: the shared voice controller's exclusive-session rule
(`packages/v1/client-runtime/src/voice-input/controller.ts:134`) still applies through `VoiceInputSession`. Its own
vitest run did not finish; the test evidence above is the lead's.

NOT RUN: Hermes bytecode export (`.hbc` size), simulator boot and screenshot on `GOAT Dev iPhone` (no Xcode on this
machine; the PR Evidence check needs it from a lane Mac), Android emulator, on-device timing or heap measurement (module
counts are static), Fast Refresh in a dev session, cargo (no Rust changed).

Modules that left app start (`apps/mobile`): `CommandPalette.tsx`, `commandPaletteItems.ts`,
`GitActionProgressOverlay.tsx`, `Goat2Memory.ts`, `incoming-share-inbox.ts`, `incoming-share-model.ts`,
`incoming-share-native.ts`, `incoming-share-storage.ts`, `ComposerDictationControl.tsx`,
`environmentWavTranscriber.ts`, `lazyVoiceRecorder.ts`, `mobileSpeechRequest.ts`, `voiceInputSession.ts`,
`lib/reserved-regions.ts`; third-party: `expo-sharing` (-4, -6,952 bytes), `expo-keep-awake` (-3, -6,720 bytes).

## Open Gaps

1. Simulator evidence for the PR head (`scripts/pr-evidence-upload.sh`) from a Mac with Xcode.
2. `expo-audio` still starts through `lib/audioSession.ts` (video previews in Markdown under the Library tab's
   artifacts browser, and `MediaVideoPlayer`); deferring it needs the `artifacts/` or `goat-bot/` owner, or an
   audio session that loads `expo-audio` lazily with tests that stub it another way.
3. `composerImages.ts` still starts through four composer modules, and `composerCameraRecovery` runs it at launch.
4. The first palette open, copy toast, dictation, share check and background memory restore now pay their module
   initialization at that moment; not timed on a device.

