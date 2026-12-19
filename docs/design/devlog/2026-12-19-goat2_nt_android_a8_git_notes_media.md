# 2026-12-19 — Android lane A8: Git, Notes and Media screens

## Goal

Port the React Native Git sheets, Notes screens, Media studio and the composer + menu with its photo, camera
and file pickers to the native Android app (`apps/mobile-android`), matching the RN Android variant
(`apps/mobile/src/**`) in behavior, navigation, copy and placement, with the iOS trunk shapes. Delete the
invented Memory editor (RN Memory is the Library memory browser, lane A2).

## Baseline

- Branch `goat2_nt_android_a8_git_notes_media`, base `goat2_native_android_trunk` `5454b173fc` (A1 navigator merged).
- Audit rows: pass 2 U5-22, U5-23, U5-26, U5-27, U5-28, U5-29, U5-30, U3-30, U3-31 and the Media destination
  behind U1-14 and U1-15 (the account menu rows are lane A1). Pass 1 TICKET-38, TICKET-42, TICKET-46.
- Out of scope: LiveView (U5-24, U5-25, lane 11F), account menu rows (A1), Library Memory browser (A2).

## Plan

| Slice | Work | Rows |
|---|---|---|
| Groundwork (lead) | Delete invented Git Write, Notes, Memory and Media Studio screens and strings use; host-call seams; lane kit `features/domainkit` | U5-26 |
| Git (worker) | `features/git`: GitOverview, GitCommit, GitBranches, GitConfirm (confirmAction) | U5-22, U5-23, TICKET-38 |
| Notes (worker) | `features/notes`: Notes, Note, NoteConflict, NoteStartWork; phone outbox | U5-27, TICKET-42 |
| Media (worker) | `features/media`: studio grid, prompt capsule, options and providers sheets, viewer | U5-28, U5-29, U5-30 |
| Composer attach (worker) | `features/composerattach`: RN + menu, Photo Picker, camera, documents, attachment strip | U3-30, U3-31, TICKET-46 |
| Wiring (lead) | One registration per route in `WorkspaceDestinations.kt`; thread "Open git controls"; `GoatCoreClient` gains `ComposerAttachHostCalls` | U1-14, U1-15 (destination) |

Workers ran on Antigravity `gemini-4-neon` (high) in parallel on disjoint files, one Gradle build at a time
through a lock. The lead switched from Antigravity Claude to Codex `claude-opus-5-5` mid-lane (owner model rule).

## Decisions

- Copy is Kotlin string literals: `values/strings.xml` stays in key parity with the iOS catalog (Wave8F test).
- Host calls default to `hostCallNotAttached()`; demo data lives only in the `Preview*HostCalls` classes.
- RN Android stubs `ThreadGitControls` (`ThreadGitControls.android.tsx` returns null), so the iOS quick-action
  and compact git menu logic a worker ported was removed. The entry is RN's header action "Open git controls"
  (`ThreadHeader.tsx:171-176` -> `ThreadRouteScreen.tsx:674-684` GitOverview on phones), added to the thread
  tool strip and shown only when GitOverview is registered.
- Git mutations run on a per-thread runner in `GitActionStateStore` so closing a sheet never cancels them.
- The composer applies the contract's send-time check (`chatAttachment.ts:208-225`, 100 items, 80 MiB images).
- Robolectric: an open Material `DropdownMenu` polls its position every frame; with the default unpaused
  Choreographer `looper.idle()` spins until the heap runs out. The demo walk and the Notes restore test pause
  the Choreographer with a 16 ms frame delay.

## Hooks in files owned by other lanes

- Thread screen (A3): `ThreadDetailScreen.kt` (+ menu and attachment strip slots, Git pill),
  `ThreadComposerComponents.kt` (slots), `ThreadComposerSheets.kt` (invented attach sheet removed),
  `ThreadViewModel.kt` (`addAttachments`, send-time limit), `core/ThreadModels.kt` (uri, mime, size on
  `ComposerAttachment`).
- Shared test harness: `ContactSheetWalk.kt` step 4 expects the RN menu, `DemoContactSheetTest.kt` pauses the Choreographer.
- Trunk merges: lane A4's restyle of the invented Memory editor and M4B factory, and the trunk tests for the invented
  Media Studio and Memory (`M4BMediaStudioTests`, `MemoryRestyleRenderTest`, `Wave7GM4BDomainSurfacesQualityTest`),
  were removed with those screens (U5-26).

## Reviews

- Round 1, Codex `gpt-6.1-terra` xhigh, head `2da49e9e6a`: six P1 (video playback, git scope, note state on
  recreation, unbounded media pick read, eager media grid, 80 MiB image total). All fixed in `71adc1aa83`,
  `6fd06792ac`, `1d1456538a`, `16c7685994`.
- Round 2 (last), same model, head `16c7685994`: two P1. Git results were only visible inside the Git sheets, so a
  push or PR from GitConfirm reported nothing on return (RN `ThreadRouteScreen.tsx:1220-1224`
  GitActionProgressOverlay); host videos were fetched whole into memory before the 96 MiB check (RN
  `environmentMediaUri.ts:110` streams). Fixed in `3c946546b9` (thread-screen progress toast with RN's 5 s success
  dismiss; new `openMediaStream` host call copied into the bounded cache file). No third round (two-round cap).

## Results

Observed at head `22821c4384` (trunk `4721053ba2` merged), one fresh run of
`:app:testDebugUnitTest :app:assemblePreviewDebug` (`BUILD SUCCESSFUL`, exit 0). This devlog commit follows it
and changes no code.

| Task | Classes | Tests | Failed | Skipped |
|---|---|---|---|---|
| `testDevDebugUnitTest` | 118 | 815 | 0 | 1 |
| `testProductionDebugUnitTest` | 118 | 815 | 0 | 1 |
| `testPreviewDebugUnitTest` | 118 | 815 | 0 | 1 |
| `contactSheetPreviewDebug` (headless renders, demo walk) | 19 | 19 | 0 | 0 |

- `:app:assemblePreviewDebug` built the preview APK. `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: 0 findings.
- Evidence: headless Robolectric renders, Light and Dark, under `app/build/outputs/a8-evidence/{git,notes,media,composerattach}`
  and the demo walk's thread and + menu shots.
- Red first: worker tests ran red before their code; the lead's limit test ran red (unresolved reference) before the
  code. The round 2 tests (`GitActionProgressTest`, `MediaVideoStreamTest`) were written before the code but first run after it.
- NOT RUN: emulator or device capture (no emulator on this host; evidence is headless). NOT RUN: live host calls; every A8
  host call returns "not attached" until the live client (M3-INT) binds it, so the release build shows each screen's
  not-connected state.

## Open

- Live client: bind `GitHostCalls`, `NotesHostCalls`, `MediaHostCalls` (now with `openMediaStream`) and `ComposerAttachHostCalls`.
- Preview media has no demo video file, so a demo video item stays on "Loading video" or shows "Video unavailable".
- The "Open PR" label picks MR for GitLab URLs and PR otherwise; RN matches the URL against every source control client.
