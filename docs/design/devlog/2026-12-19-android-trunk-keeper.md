# 2026-12-19 Android trunk keeper

Branch `goat2_native_android_trunk` integrates the open Android native branches for the native port
(Native Port Charter, 2026-12-19). This entry records the keeper's verification and changes.

## State on 2026-12-19

- Base: `origin/goat2` 35886fd5232 (merged once into the trunk at 68e4fe35784).
- Integrated branches (tip in trunk): wave7b_android_design_sync 5333d2862b4, wave7c_android_core_tabs ef864f97af5,
  wave7d_android_thread_feed 948a2e1055a, wave7e_android_m4a_dev_surfaces 11a88c6b729,
  wave7f_android_m4c_control_surfaces 489b411b9da, wave7g_android_m4b_domain_surfaces 9f097e43a9d,
  wave7i_android_provider_glyphs f6533a4c4bd, wave8c_android_usage_palettes_haptics 8599229aba1,
  wave8e_android_media_qr_picker c9ad87fcfe1, wave8f_native_i18n_catalogs d17d507172c.
- The textual merges compiled with no fixes: `:app:compilePreviewDebugUnitTestKotlin` reported zero errors.

## Debug-only demo launch

- `apps/mobile-android/app/src/debug/java/si/goat/mobile/DemoLaunch.kt` boots the app on `PreviewGoatCoreClient`
  fixtures when started with `--ez si.goat.mobile.DEMO true`. The `src/release` twin ignores the extra.
- `MainActivity` no longer passes `onTogglePreviewDemo`, so the "Enter interactive preview mode" button in Library
  settings and Pairing (no RN counterpart) stops rendering. The dead parameters remain in lane-owned files.
- Release proof: `DemoLaunchReleaseTest` (release unit-test source set) and
  `:app:verifyPreviewReleaseExcludesDemoLaunch`, which scans the minified preview release APK dex for the extra and
  fixture strings. Before the change that APK contained `@android-builder` (2 hits), the fixture bot subtitle (1) and
  "Enter interactive preview mode" (1).

Launch for captures:

```
adb shell am start -S -n si.goat.goat2.native/si.goat.mobile.MainActivity --ez si.goat.mobile.DEMO true
```

## Verification (head after the demo launch commit)

Environment: Linux build host, Temurin 17 from the Gradle JDK cache as `JAVA_HOME` (the system JDK 21 has no javac).

| Gradle task | Tests | Failures | Skipped |
|---|---|---|---|
| `:app:testPreviewDebugUnitTest` | 247 | 0 | 0 |
| `:app:testPreviewReleaseUnitTest` | 247 | 0 | 0 |
| `:app:testDevDebugUnitTest` | 247 | 0 | 0 |
| `:app:testProductionDebugUnitTest` | 247 | 0 | 0 |

`:app:assemblePreviewDebug`, `:app:assemblePreviewRelease` and `:app:verifyPreviewReleaseExcludesDemoLaunch` succeeded.

## Findings

- No CI job builds or tests `apps/mobile-android` or `apps/mobile-ios`; the opt-in labels cover Rust, web, RN
  (`apps/mobile/`) and Pen only. Local Gradle runs are the only proof for this tree.
- Activity recreation (rotation, dark mode) loses state: `WorkspaceShell.kt:183-189` clears the open thread in a
  `LaunchedEffect(coreClient)` that runs again after recreation, and the tab view models (`WorkspaceShell.kt:153`)
  are plain `remember` objects, so the Threads filter resets.
- Screens with no caller on the trunk: `M4CScreenFactory` (Settings, Machines, Fleet control, Notifications,
  Diagnostics), `M4BScreenFactory` (Git write, Notes, Memory, Media Studio, Live view), `UsageScreen`,
  `ImageLightboxView`, `LiveQRScannerView`, `PhotoAttachmentPickerSheet`.
- The core tabs carry the same class of invented UI as the iOS audit found (Threads "Grouped / Flat / Owned agents
  only" and status pills, Inbox buckets "Needs You / Running / Unread Done / Snoozed").

NOT RUN: TalkBack walkthrough; foldable and tablet emulator captures.

## Keeper moved to a macOS build host (later on 2026-12-19)

The Linux host that ran the first keeper went down at `ed7fdc12175`. The keeper continues on a macOS
arm64 build host with no emulator.

### Android toolchain on the macOS host (owner-approved one-time install)

- JDK: Temurin 17.0.21.1+2 from Adoptium's tar.gz (SHA-256 checked), unpacked into the user JDK folder,
  because the Homebrew `temurin@17` cask is a `.pkg` that needs `sudo`. Gradle runs with
  `JAVA_HOME=$(/usr/libexec/java_home -v 17)`.
- Homebrew cask `android-commandlinetools` 15859902 (sdkmanager 22.0). SDK root `~/Library/Android/sdk` holds
  `platform-tools` 37.0.3, `platforms;android-35` rev 2 and `build-tools;34.0.0` (the AGP 8.7.3 default; the
  project pins none). SDK licenses accepted with `sdkmanager --licenses`. No emulator, system image, AVD or NDK.
- Each worktree points Gradle at the SDK with an untracked `apps/mobile-android/local.properties`
  (`sdk.dir=...`), ignored by `apps/mobile-android/.gitignore`. Shell profiles are unchanged.

### Headless contact sheet

`apps/mobile-android/app/src/testPreviewDebug/java/si/goat/mobile/contactsheet/` renders the contact sheet
without an emulator and without new dependencies:

- `DemoContactSheetTest` launches `MainActivity` with the debug demo extra under Robolectric (SDK 34,
  411x891 dp at xhdpi, native graphics) and walks the app in Light and Dark.
- `ContactSheetWalk` is the walk: each step clicks the control a user would (tab, row, pill, account
  button, model chip, attach button, Back), asserts a text that only the target screen shows, then captures.
  A screen in the sheet is therefore reachable from the shell on the debug demo launch.
- `ComposeWindowDriver` lists the app's windows (`WindowManagerGlobal`), clicks merged semantics nodes by
  label through their `OnClick` action, dismisses sheets through `Dismiss`, runs pending measure passes
  (`RootForTest.measureAndLayoutForTest`, without it a freshly switched Scaffold body has no nodes) and
  draws every window in z-order with its dim. It clears the initial keyboard focus Compose gives the first
  text field in a window that is not in touch mode, which a phone does not show.
- Output: `apps/mobile-android/app/build/outputs/contact-sheet/` (14 screens x 2 themes, the whole walk in
  `android-trunk-contact-sheet.png`, and one half-size sheet per theme in
  `android-trunk-contact-sheet-light.png` and `-dark.png`). Run it alone with
  `./gradlew :app:testPreviewDebugUnitTest --tests 'si.goat.mobile.contactsheet.*'` (about 10 s warm).
- It lives in the `testPreviewDebug` source set, so it runs once per gate, in the preview debug flavor only.

Screens in the walk: Threads, Bots, Inbox, Library, Pull Requests, PR detail, Diff Viewer, Archive
(Threads "Archived" filter), Thread, thread Files, thread Terminal, model picker sheet, attachment picker
sheet, Connections & pairing. The ledger in #6522 lists the RN routes behind them.

### Rechecked on the macOS host

- The ten constituent branches have no commits beyond the tips merged into the trunk.
- The "no caller" list above still holds: `M4CScreenFactory` and `M4BScreenFactory` are referenced only by
  their own route registry files, and `UsageScreen`, `ImageLightboxView`, `LiveQRScannerView` and
  `PhotoAttachmentPickerSheet` have no caller outside their own files.
- Not merged, waiting for a coordinator MERGE: `goat2_wave11f_android_remote_voice_board`,
  `goat2_wave12f_android_settings_bot_full`, `goat2_wave12g_android_awareness_review_cloud`.
- 23 files under `app/src/main` are over the Native Port Charter's 600-line cap, each owned by its lane:
  GoatProviderGlyph.kt (1606), LiveQRScannerView.kt (1431), ThreadFeedComponents.kt (1349),
  ThreadComposerSheets.kt (1193), PhotoAttachmentPickerView.kt (1141), UsageComponents.kt (984),
  ImageLightboxView.kt (972), LiveViewViewModel.kt (826), ThreadInteractiveCards.kt (824), NotesViewModel.kt (806),
  ThreadViewModel.kt (762), PullRequestsComponents.kt (731), NotesComponents.kt (727), MemoryComponents.kt (679),
  WorkspaceShell.kt (675), GitWriteViewModel.kt (645), LiveViewComponents.kt (636), MemoryViewModel.kt (635),
  GitWriteComponents.kt (635), TerminalViewModel.kt (632), TerminalState.kt (625), ThreadUiState.kt (607),
  LiveViewModels.kt (607).

NOT RUN: emulator captures (no emulator on the macOS host; the sheet is headless Robolectric).

## Batch 2 (after #6522 landed in goat2 at `67b5a7b11abc`)

- The repository deleted `goat2_native_android_trunk` when #6522 merged; the keeper pushed it back at
  `67b5a7b11abc`. After each landing into goat2 the branch has to be pushed back.
- Merged on coordinator MERGE, in order: #6545 (12F Settings hub and GOAT Bot, head `a7cef1fdac2`), #6547 (A1
  route table, navigator, link parser, stack host, head `98ae355bd1d`), #6537 (12G agent awareness, PR inline
  review and decisions, cloud and projects, head `a66bf5f2208`), plus `origin/goat2` (native Android CI workflow,
  iOS trunk; nothing under `apps/mobile-android`).
- #6545's delete list was applied in its merge commit: `features/settings` except `SettingsState.kt` (trimmed to
  the `M4CServiceError`, `M4CResult` and biometric authorizer types 12F imports), `features/machines`,
  `fleetcontrol`, `notifications`, `diagnostics`, `ui/features/library/LibrarySettingsCards.kt` and the four 7F
  tests. `LibraryScreen` lost the Notifications, Appearance and Storage & diagnostics cards that lived in the
  deleted file (RN `LibraryTabScreen.tsx` has none of them).
- `node scripts/check-discipline.ts` flagged `Thread.sleep(30)` in 12F's render test; it now advances
  Robolectric's virtual clock with `idleFor`.
- With the 12F Robolectric Compose tests in the same JVM, the contact-sheet walk's clicks stopped recomposing (the
  walk passed alone, failed in the full task every time). Sending snapshot apply notifications did not help. The
  `contactsheet` package now runs in `:app:contactSheetPreviewDebug`, one fresh JVM per class, with the preview
  debug unit-test classpath; `:app:testPreviewDebugUnitTest` excludes it and `:app:testDebugUnitTest` runs it.
  A failing walk step saves `FAILED-step<n>-<theme>.png`.
- Owner rulings recorded for the integration PR: the RN About rows "Check for app updates" / "Install app update"
  and the APK self-update row are not ported (12F built "Updates" and "Check for app updates" in About:
  `SettingsSuitePageBodies.kt:155,160`, listed for removal); Android now follows the iOS trunk's look for chrome
  (A4 owns the shared components), with RN as the behavior truth.
- Merged later in batch 2 on coordinator MERGE: #6563 (11F, `808a215f037`), #6565 (A10, `f290470e872`), #6570 (A5,
  `71aad745fe0`, hosted Native Android job green first). Integration PR #6575 (head `77e359b447` at opening).
- Root cause of the cross-test failures: a Robolectric test that destroys an activity with Compose content while a
  frame is pending leaves Compose's process-wide UI dispatcher waiting for a frame Robolectric dropped at the
  per-test looper reset, so every later Compose test in that JVM stops recomposing (12G `Wave12GDecisionHistoryTest`
  and `Wave12GFinalReviewUiTest` failed 11 tests per flavor; they passed alone). Bisected to `DemoLaunchDebugTest`;
  `DemoLaunchDebugTest`, `DemoLaunchReleaseTest` and `WorkspaceActivityRobolectricTest` now drain the main looper after
  `destroy()`. Rule: every Robolectric test that builds an activity with Compose content drains the looper after
  destroying it.
- Gradle and Kotlin daemons get 4 GB in `apps/mobile-android/gradle.properties` (kotlinc ran out of memory at 2 GB on
  the merged trunk); `--max-workers` stays a command-line choice.

### Emulator walk at `77e359b447`

`goat-dev` (Pixel 8, API 35, arm64) on the macOS build host, preview debug APK from that head, demo launch, Light and
Dark, driven only through GOAT Phone Use. All 14 screens of the headless walk open. Substitutes: a bot card opens an
empty "New thread" (`ui/workspace/WorkspaceShell.kt:498`; RN opens the GOAT Bot chat,
`apps/mobile/src/features/workspace/BotsTabScreen.tsx:495-507`); the account button opens "Change machine" directly
(`WorkspaceShell.kt:285,306`; RN opens `AccountMenuPopover`). Defect: the pairing header draws under the status bar
(`ui/features/pairing/PairingChrome.kt:93`), which headless renders cannot show. Phone Use notes: `device.screenshot`
answered HTTP 503; a transient privacy curtain on every sheet open makes `waitStable` refuse and later calls in the
cell answer `policy_denied`; only the last screenshot of a cell is stored unless each is passed to `screen.emitImage`.

## Batch 3 (#6577, #6600, #6611, #6619, #6605)

- Merged on coordinator MERGE after the hosted Native Android job (and UI screenshot where asked) was green on the
  named head and the local gate passed on the merge result: #6577 (A4 look), #6600 (A13 Usage), #6611 (A5 pairing
  follow-up), #6619 (A10 pass-4, head `35a3bfec9e9`, trunk `8a5858bcc7`), #6605 (A4 PR 2, head `b7873eccc66`, trunk
  `d8123ac490`). Gate at `d8123ac490`: 711 tests in each of previewDebug, devDebug, productionDebug and previewRelease, 0
  failures, 1 skipped; 15 contact-sheet classes, 0 failures; `assemblePreviewDebug` built.
- The hosted Native iOS job failed on #6619 and on the integration PR #6575:
  `Wave8FLocalizationCompletenessTests.testExactParityBetweenCatalogAndGoatL10nKeysAcrossAllDomains` requires the shared
  `apps/mobile-ios/Resources/Localizable.xcstrings` and `GoatL10nKey` to match 1:1, and A10 (#6565, #6619) added 45
  `adaptive_*` and `palette_*` keys to the catalog only. `e105ede41c` adds the 45 cases with their English catalog
  values to `apps/mobile-ios/Sources/DesignSystem/GoatL10n.swift`. Rule for Android lanes: a key added to the shared catalog
  also gets its `GoatL10nKey` case and `defaultValue`.
- Shared-machine Gradle rule (coordinator, after a lidge incident): never run a bare `./gradlew --stop`, it stops other
  lanes' daemons mid-build. The keeper's gate now runs with a private registry
  (`-Dorg.gradle.daemon.registry.base=<scratch dir>`) and stops only that registry's daemons; it also waits for load per
  core to drop to 1.5 before it starts.

## Batch 3 landing (#6575) and the hosted CI fixes

- Merged on coordinator MERGE after batch 3: #6628 (11F pass 4, `d540490afb`, 754 tests per flavor), #6616 (A7 pull requests, `f4da25ec7d`, 907), #6639 (12F2 Settings and GOAT Bot, `796c6fd8cf`, 989; the #6616 conflict in `GoatCoreClient.kt`, `PreviewGoatCoreClient.kt` and `WorkspaceDestinations.kt` was additive and resolved in the merge commit). All with 0 failures.
- `5b208e2c0e` `WorkspaceDestinationsUniqueRegistrationTest`: `GoatDestinationRegistry.register` silently replaces a screen, so each lane's registration function must own a disjoint set of routes and the workspace registry must hold exactly their union. A lane that adds a registration function adds one line to each list; no assertion is loosened.
- Localization keys are shared between the two native apps. `4721053ba2` drops the ten `live_view_*` strings that `goat2` (#6546) removed from the iOS catalog, and `866c382c38` removes the iOS test's Android-only exception for them. Rule (release coordinator): when either integration PR changes localization keys, the other platform's keys change in the same PR, or the two integration PRs land back to back.
- `b4a620eb70` The hosted Native Android job ran the Kotlin daemon out of memory once #6616 landed. The workflow passes `-Pkotlin.daemon.jvmargs=-Xmx4g` on the command line, which overrides `gradle.properties`, and every Kotlin compile task shares one daemon. On CI only (`CI=true`), `app/build.gradle.kts` gives Kotlin compile tasks one build-service slot at a time and a 6 GB daemon (a task property, which wins over the command line). Shared hosts keep the 4 GB settings. A re-run of a failed PR job does not pick this up, because the re-run reuses the original merge SHA; lanes merge the trunk instead.
- Gate script: private Gradle daemon registry (`-Dorg.gradle.daemon.registry.base=<scratch>`, stopped with the same registry, never a bare `--stop`); it starts only with the lock held and CPU idle at 30% or more.
- Emulator walk at `b4a620eb70`: #6616's Edit title and Add comment sheets keep typed text across rotation. Settings is reachable only through the account button's "Change machine" page and Back (A1 has not added the account menu). The pairing page's back arrow sits inside the status bar and Phone Use refuses the tap there (`PairingChrome.kt:93`). The bot card still opens a new thread instead of GOAT Bot (A1).
- #6558 round 3 (live client, isolated scratch host): pairing reached the host and was accepted without any confirm or code screen on the phone. The app then aborted when it opened the Pen socket (ART: "attempting to detach while still running code" on a JNI thread), and it aborts the same way on every launch with the stored pairing. P2 to P5 did not run.
