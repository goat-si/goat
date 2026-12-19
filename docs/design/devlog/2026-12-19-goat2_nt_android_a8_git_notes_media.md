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

## Delta after PR #6656 (trunk merge, fix-check, pass 7)

Base `goat2_native_android_trunk` `b4a620eb70` merged (it contains #6616 lane A7 and #6639 12F2). Bundle prerequisite
`c8f522a733` (the #6656 head).

- Fix-check, Codex `gpt-6.1-terra` xhigh continued: the stream close error could escape the video player (P1), fixed
  in `4c0b7b52c7` with failing-first tests; repeat VERDICT: ship. Open P2s, fixed forward: the video copy does not stop
  early on cancel; host videos download whole (96 MiB cap) before play.
- Trunk merge: A7's `PullRequestCoreCalls` and A8's `GitHostCalls` both declared `linkThreadPullRequest`. One RN call,
  one host call: the Git overview links, unlinks and watches through A7's calls by URL and reloads the git status
  (`6e46ccf1cc`). A8's routes moved into `registerGitNotesMediaDestinations`; the coordinator approved adding that
  lane to `WorkspaceDestinationsUniqueRegistrationTest` (`110f393b83`).
- Pass 7 rows in this delta, one commit each: N8-301 P0 (`1c94d55561`: linked PR row, Open PR and the git toast
  open the PullRequest route, else the browser), N8-303 (`7679106f85`), N8-302 (`12c0a82c5e`), N8-506
  (`e8c366eb5d`), N8-304 and N8-505 environment half (`23b8536dd7`), N8-305 (`2f3fe5934b`), N8-308 first half
  (`05a8c6737e`). Confirmed by the merge: N8-501, N8-502, N8-505 first half.
- Follow-up: N8-306 (GitConfirm fitToContents needs lane A1's route table and its pinned test), N8-307 (localized
  copy), N8-304 rest (hide Git without a local workspace, header placement, with A3), N8-308 rest (question card
  pickers, with A3).

Observed at `7b5f762981`, one fresh run of `:app:testDebugUnitTest :app:assemblePreviewDebug` (`BUILD SUCCESSFUL`):

| Task | Classes | Tests | Failed | Skipped |
|---|---|---|---|---|
| `testDevDebugUnitTest` | 163 | 1056 | 0 | 6 |
| `testProductionDebugUnitTest` | 163 | 1056 | 0 | 6 |
| `testPreviewDebugUnitTest` | 163 | 1056 | 0 | 6 |
| `contactSheetPreviewDebug` | 21 | 21 | 0 | 0 |

`check-discipline` 0 findings. NOT RUN: emulator or device; live host calls.

## Follow-up after #6656 landed (trunk a29569620c)

One commit per row: evidence (`fdbfee2622`, corrected by `6f14d92677`), N8-306 `eb79dff337`, N8-304 `eef5591f33`,
N8-307 `75579103c8` + `230e95b0fe`, N8-308 `f53e0c00bf` + `42f9d362be`, N10-101 `a0625c51ac`, N8-501 `476f9482a4` +
`af5530ff3c`.

- Evidence: `13-attachment-picker` equalled `09-thread` because the shot was taken while the DropdownMenu popup was still
  transparent at the start of its enter animation (probe: 0 drawn pixels at once, 10,367 after three seconds of
  frames). Robolectric draws it; the walk now settles first and also captures the question card's menu. The earlier
  note that this was a headless limit was wrong.
- N8-501: the Git overview's linked pull requests now come from lane A7's `ThreadPullRequestsStateHolder` and
  `LinkedPullRequestRow` (RN uses the same components in both places); A8's copy in the git status is gone.
- Review (Codex `gpt-6.1-terra` xhigh, two rounds): round 1 found 3 P1. Fixed: per-question attachments
  (`42f9d362be`) and the Link row gate (`af5530ff3c`). Kept: question attachments, like every A8 host call, wait for
  the live client (M3-INT); the reviewer accepted this in round 2. Round 2 VERDICT: ship.
- Dependencies: RN's multi-question request submission needs lane A3's ask model (answers keyed per question, one
  submission, a two-card test). The Git control's place in the top header waits for lane A3's header. The draft
  screen's + menu (N8-506) waits for lane A9's NewTaskDraftScreen. Preview: lane A7's demo pull request store knows
  env-office and env-laptop, not the demo threads' host-mac-lan.
- Open P2: camera capture ownership and MediaStore work on the main thread (AttachmentPickerLauncher); the linked
  list's load effect is not keyed on the holder; lane A3 thread files over 600 lines grew.

Observed at `af5530ff3c` (one fresh `:app:testDebugUnitTest :app:assemblePreviewDebug`, BUILD SUCCESSFUL): each of
dev, production and preview 179 classes, 1119 tests, 0 failed, 6 skipped; `contactSheetPreviewDebug` 22/22;
check-discipline 0 findings. NOT RUN: emulator or device; live host calls.

### Delta on #6700 (keeper walk at 9983a66ffe)

- In-app pull requests in the demo: the resolver also resolves an unlinked pull request of the thread's repository,
  as RN nativePullRequestDestination does (`0524121f63`), and the demo branch PR #6436, unknown to lane A7's
  fixtures, became #6541 (`b9d14fc83b`). The #6547 row the keeper saw came from A8's old git-status copy, which
  #6700 removes; after #6700 and A7's #6701 the linked rows come from A7's fixtures.
- Media Studio "Library": the only Library control is the prompt capsule's + menu item, and it works like RN
  (Choose image mode with the Images filter). A tap-through render pins it (`9acecfdd03`). Not reproduced
  headless; the keeper's emulator walk is the check.
- Observed at `9acecfdd03`: each flavor 179 classes, 1120 tests, 0 failed, 6 skipped; contactSheetPreviewDebug 22/22;
  check-discipline 0. NOT RUN: emulator.
