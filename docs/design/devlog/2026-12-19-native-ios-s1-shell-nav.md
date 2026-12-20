# Native iOS shell and navigation (lane S1)

Opened 2026-12-19. Lane S1 of the native iOS port: the workspace shell, the RN route table and the
navigator every other lane mounts its screens through. Truth is the React Native app at
`origin/goat2` 65516bca12 (`apps/mobile/src/**`). Base `goat2_native_ios_trunk` e7a04deceb.

## Work

- PR 1 (#6525, branch `goat2_nt_ios_s1_shell_nav`): `apps/mobile-ios/Sources/Navigation/`.
  - `GoatRouteName`: every RN root route; presentation, title and linking path from `Stack.tsx`.
  - `GoatRoute`, `GoatDestinationRegistry`, `GoatNavigator`, deep links.
  - Shell wiring: retained tab slots, hidden Settings tab, default tab Bots.
- PR 2 (branch `goat2_nt_ios_s1_shell_ux`):
  - layout rule and iPad shell (primary column = selected tab + bottom tab bar, per-tab empty detail,
    `sidebar.left` toggle);
  - dock actions (GoatBot, new task, New terminal), dock hidden with the keyboard, no root banner;
  - RN account popover rows and Media Studio machine list;
  - Threads status pill as a button to Environments.

## Decisions

- Route names keep RN's spelling as raw values. `Home` is the workspace itself, not a route.
  `ComponentCatalog` and `NotFound` are not ported.
- An unregistered route is refused at `navigate`/`selectDetail` time: a fault log plus
  `assertionFailure`, and no navigation. Account-menu rows and the status pill show or enable only
  when their route is registered, matching RN, which hides rows without a working screen.
- iOS detents: RN `formSheetDetents(x, y)` is `[x, 1]` on iOS (`native/sheet-surface.ts:8-11`), so
  `y` is ignored.
- Split rule (`lib/layout.ts:126-160`): iPad splits on a regular size class with usable width >= 600.
  Other devices split only at 720 x 600, which no iPhone reaches. The audit acceptance "large iPhone
  keeps the dock in landscape" holds.
- `openThread` keeps the current tab. RN's `selectWorkspaceDetail` switches to the page's tab
  (`workspace-tabs-state.ts:45-50`); the tab lanes choose `navigator.selectDetail` where RN uses it.

## Audit rows (checked against the trunk at e7a04deceb)

- TICKET-01 dock shadow row: already 16 / 8 / 0.08-0.36 on the trunk (`WorkspaceGlassChrome.swift`). No change.
- U1-14: RN's Bots empty detail also says "Select a thread" with New thread
  (`WorkspaceEmptyDetail.tsx:19-72`); only Inbox and Library are blank.

## Proof

- PR 1 at 8c2afd4412 (observed, Xcode 27.3):
  - `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0.
  - `swift test`: 416 executed, 0 failures, 4 skipped. `GoatNavigationTests`: 16/16.
  - iOS Simulator build with warnings as errors: BUILD SUCCEEDED.
  - check-discipline: 0 findings.
  - Review: round 1 FAIL with 7 P1, all fixed; round 2 PASS.
- PR 2 at 60d7d295f5 (observed):
  - warnings-as-errors build: exit 0.
  - `swift test`: 426 executed, 0 failures, 5 skipped. `S1WorkspaceShellTests`: 9/9.
  - iOS Simulator build: BUILD SUCCEEDED.
  - check-discipline: 0 findings.
- An early run on a shared review checkout does not count: another review moved that checkout
  during the run.
- Headless renders: `S1ShellEvidenceRenderTests` (`GOAT_SNAPSHOT_DIR`).
  - On the iOS Simulator, `CALayer.render` draws no glass or material, so the phone dock and the
    popover come out without their backgrounds. Phone evidence therefore uses the macOS-host renders.
  - iPad evidence uses the Simulator renders.
- NOT RUN: simulator captures of the running app. This machine has no XcodeGen; the trunk keeper
  captures after merge.

## Pass-3 rows (trunk 9066f3fcd5)

- P3A-01, -02, -04, -06: the account-menu rows open RN's routes through the navigator.
- P3A-07: the "Open PR in browser" card is deleted.
- P3A-03: no Pull requests badge outside demo mode.
- P3A-09: avatar and card both show "G".
- P3A-12: the fallback shadow is kept on the header circle and the machine pill.
- Not done:
  - P3A-08 (fleet subtitle): the native workspace snapshot carries no relayed-fleet counts.
  - P3A-12 for the Library machine chip: that chip is in `LibraryTabView.swift` (lane S5).

## Files inspector follow-up, pass-10 rows (trunk d4f7bd0934, branch `goat2_nt_ios_s1_inspector_followup`)

- P10O2-03: Toggle sidebar closes the files inspector and shows the sidebar while the inspector suppresses
  the sidebar (RN `AdaptiveWorkspaceLayout.tsx:401-411`). Test `S1FilesInspectorTests`.
- P10O2-05: `goatRouteDestinations` keys each screen by its route, so a second file picked from the
  column draws its own screen. Hosted test `S1RouteIdentityTests` (real `NavigationStack`).
- P10O2-06, disproved: RN `ProjectFiles` has no thread, so it draws its own browser and no column
  (`ThreadFilesRouteScreen.tsx:366`). A project file (RN `NewTaskFile`, the file screen) keeps the
  column, which native already did. Pinned by a test.
- Found while reading RN: `ThreadFiles` with the column is the thread with the tree in the column, and a
  picked file replaces the page (`ThreadFilesRouteScreen.tsx:366,421-423,445-476`). Native drew a
  second tree. Fixed with `WorkspaceThreadFilesScreen`.
- P10T1-03: thread screens get a board service from `GoatThreadBoardProviding`; the Preview client has
  one, the live client has no board transport yet.
- #6669 known gap closed: the inspector is applied to the `NavigationSplitView`, so a file pushed in
  the detail column keeps the column beside it (checked on GOAT Dev iPad).
- With the inspector at the split-view level the measured sidebar width (window minus detail width)
  stopped meaning anything, and the sidebar stayed squeezed beside the column. The rule now uses RN's
  list column width (32% of the window, 280-380 points, `lib/layout.ts:24-25,193-216`), which the split
  view also gets as its column width (`createWorkspaceStackNavigator.ios.tsx:314,373-377`).
- P10O2-04: the shell passes the Files lane's `FileInspectorControls` (#6666) to file screens when it
  has the column: Return to chat and Show/Hide file navigator.
- P10CD-03: not reproduced. iPhone 17e and GOAT Dev iPhone (both iOS 27.3; this Mac has no 27.0
  runtime), Inbox, codesign approval expanded: Phone Use listed the four dock buttons in both states.
  On iPhone 17e it reported 56 elements both collapsed and expanded, which points at the bridge's
  element limit seen earlier on Inbox.

## App link schemes (trunk d2becc1c1a, branch `goat2_nt_ios_s1_link_schemes`)

- Each native build registers one scheme from `GOAT_URL_SCHEME` (`Configs/*.xcconfig` into
  `CFBundleURLTypes`): Preview `goat2-native`, Dev `goat2-native-dev`, production cutover `goat2`. The
  Preview and Dev schemes differ from RN's `goat2-dev` and `goat2-preview` (`mobileAppIdentity.ts:20-41`)
  so both apps can be installed on one device.
- `GoatDeepLink.schemes` was RN's three, so no link reached the Preview or Dev build. `GoatNavigator.open(url:)`
  now takes `GoatDeepLink.appSchemes`, read from the bundle's own URL types.
- RN accepts all three of its schemes in every build (`App.tsx:264`) because its widgets always use `goat2`
  and iOS hands a widget URL to its own app (`mobileAppIdentity.ts:50-54`). The native app has no widget,
  so it takes only what it registers; a native widget would need `goat2` added here.
- `GoatDeepLink.acceptsScheme(_:)` is the one check against the build's schemes. The Settings OAuth checks
  still list RN's schemes (`SettingsBotSettingsModels.swift:86,324`, `SettingsConnectorOAuthReturn.swift:6`),
  so OAuth stays off in the Preview and Dev builds until the Settings lane calls it.
- Device: `xcrun simctl openurl` with a `goat2-native-dev` thread link and pair link makes iOS ask "Open in
  GOAT 2 Native Dev?". Phone Use refuses that SpringBoard alert (`target_covered`), and Return or Escape do
  not answer it, so the links were not followed into the app on the device. Filed in `docs/backlog/P2.md`.

## Generic Simulator build (trunk 43990e9339, branch `goat2_nt_ios_s1_sim_archs`)

- `xcodebuild -destination 'generic/platform=iOS Simulator'` of the app targets failed to link since #6561:
  `GhosttyKit.xcframework/ios-arm64-simulator/libghostty-fat.a` is arm64 only and the generic destination
  also builds x86_64. `Configs/Base.xcconfig` now sets `EXCLUDED_ARCHS[sdk=iphonesimulator*] = x86_64`; the
  vendored xcframework is unchanged. Device builds are unaffected; Intel Mac simulators are not supported.

## Keeper walk of #6685 and pass-12 rows (trunk 77003e5681, branch `goat2_nt_ios_s1_walk_fixes`)

- Scroll position lost after Files, Back (iPhone 17e): UIKit's stack re-runs `ThreadDetailView`'s
  `.task(id: loadTaskKey)` when the screen is uncovered, and `load()` reset the feed to loading, so a new
  `ThreadFeedScrollView` landed at the newest turn. A loaded thread now refreshes in place. The hosted test
  fails only on iOS (the AppKit stack does not uncover the root the same way), so it was run with
  `xcodebuild test` on iPhone 17e as well as `swift test`.
- iPad 834 pt: after a cold start the sidebar was an overlay (first Files tap only dismissed it), and the column
  then opened beside a sidebar the split view brought back. The shown sidebar is now `.doubleColumn` (RN's
  `oneBesideSecondary`), and a write that shows it while the column needs the room is reasserted.
- P12O1-11: pushed screens are keyed by `GoatRoute.screenIdentity` (a file's line left out); the file screen
  takes a new line in place.
- P12O1-10: `.newTaskFile` gets the files column from `WorkspaceViewModel.draftFilesContext`.
- P12U-04: the duplicate `NSCameraUsageDescription` is gone, with a test for repeated keys.
- P12U-03: `GoatDeepLink.appSchemes` reads the built Info.plist, whose URL type is `$(GOAT_URL_SCHEME)`, so a
  target on `ProductionCutover.xcconfig` takes `goat2` with no code change.

## Dock, Files header, Back and linked threads (trunk 5c9f9d827f, branch `goat2_nt_ios_s1_dock_links`)

- P10CD-03: RN's dock radius also changes between 30 and 28 with the composer row (`WorkspaceMuseDock.tsx:193-197`),
  so native already matched it. The tab row now carries the tab-bar trait with selected tabs, as RN's
  `tablist` / `tab` roles (`:217-245`).
  `S1ShellAccessibilityTests.testDockTabsSitInATabBarContainer` walks the hosted shell's accessibility tree on
  iPhone 17e: without the trait no tab-bar container holds the dock on any tab (4 failures), with it all pass.
- P10O2-07: the Files column's header has the project as its subtitle (iOS 26), the thread's project for a thread,
  else "Files" (`thread-file-navigator-pane.tsx:205-206`, `ThreadRouteScreen.tsx:746`).
  NOT RUN: an iPad capture of the column. Phone Use refused the taps that open it (`policy_denied`, `target_covered`,
  nothing sent; filed in `docs/backlog/P2.md`). The subtitle text is covered by `S1FilesInspectorTests`.
- Keyboard after Back: not reproduced on iPhone 17e (iOS 27.3) with a build of trunk 5c9f9d827f: Back button,
  edge swipe, and Inbox, Open thread, composer, Back all closed the keyboard and brought the dock back (UIKit
  resigns the popped page's text field). No change made.
- P10T1-05: `GoatNavigator.openLinkedThread` follows RN `linkedThreadStep` (stay, pop, push). RN's tablet path that
  opens the linked thread in the inspector is not ported: the native inspector shows files only.

## Pass 14 P2 rows, pass 15 rows and the dock tree (trunk eff3c556a8, branch `goat2_nt_ios_s1_pass14_p2`)

- P15B-01: the feed's goat-thread links and child-agent rows (`ThreadFeedNavigation.openThread`) go through
  `GoatNavigator.openLinkedThread`, so a link to the thread below pops (RN `useOpenLinkedThread.ts:20-34`). The Agents
  sheet row is the thread-chrome lane's.
- P14B-02: `navigate` replaces a focused `ThreadFile` with the same file at another line. React Navigation 7.5's
  `navigate` would also replace a different file; native opens files from a folder screen through `navigate` where RN
  pushes (`ThreadFilesRouteScreen.tsx:723`), so other files still push.
- P14B-04: the sidebar rule takes off the horizontal safe area and uses the files column's drawn width
  (`lib/layout.ts:306-320`); the column reports it with `onGeometryChange`.
- P15B-02: a project's files without a name or a thread take the project title by id from the workspace's threads.
  NOT done: the directory subtitle. RN shows the directory for a folder route (`ThreadFilesRouteScreen.tsx:732`); native
  learns a file route is a folder only when `FileScreenViewModel` loads it, so that needs a Files-lane hook.
- P14A-03: Preview and Dev use `$(DEVELOPMENT_TEAM).` in `GOAT_KEYCHAIN_ACCESS_GROUP`; `CutoverTargetsIdentityTests`
  expected the old value.
- Dock tree (keeper walk of #6721): the tab-bar trait turned each slot's icon and text into tabs of their own in UIKit's
  automation tree (what Phone Use and UI tests read). VoiceOver's tree already had four tabs. Each slot now represents
  itself as one Button with RN's label and selected state (`accessibilityRepresentation`). The test walks
  `automationElements`: eleven elements on the trunk strip, four now. Phone Use on iPhone 17e lists four tabs and a tap
  through the snapshot selects Library. `.accessibilityElement(children: .ignore)` on a Button left two elements per tab,
  and `.accessibilityHidden` on the label left the children.

## Thread screen focus effects and demo identity (trunk f355c1609a with #6728's head fcff682322, branch `goat2_nt_ios_s1_thread_focus`)

- P14B-01 with P14B-08: RN's thread screen visits the shown thread (`ThreadDetailScreen.tsx:1227-1233`, tracker in
  `packages/client-runtime/src/state/threadVisits.ts`), claims the Pen active scope while focused
  (`ThreadPenFocusScope.tsx`, `connection/penActiveScope.ts`) and lands at the newest message when a return finds the
  feed changed (`useThreadFeedReturnLanding.ts:52-121,173-178`). Native did none of it: opening a thread never cleared
  unread or Woke, the live client's active surface stayed on the last loaded thread, and since #6711 a return only
  refreshed in place.
- `ThreadScreenFocusEffects` (hook `.threadScreenFocusEffects(viewModel:isDraft:)` in `ThreadDetailView`) holds:
  - `ThreadVisitTracker`: one visit when the thread shows, later updates at most every 10 s, at once when a run
    finished, at the later of `updatedAt` and the lifecycle `wokeAt`, through `markThreadRead(threadID:visitedAt:)`
    (#6728). The workspace then reloads. As in RN the tracker lives with the screen, not with focus. The native shell
    has no `lastVisitedAt`, so an update counts as new when its time is later than the last one visited.
  - `ThreadFocusSurfaceClaims`: RN's claim stack, driving `setActiveSurface` on the live client (workspace when no
    claim is left).
  - `ThreadFeedReturnTracker`: RN's tracker. The in-place refresh on return moved from the screen's load task into
    the focus effects and is the catch-up. RN's `jumping` input has no native counterpart.
- RN `viewLiveThread` (`ThreadComposer.tsx:651-663`, `state/liveCall.ts:117`) moves an open voice call to the focused
  thread. The native app has no voice call, so nothing was ported.
- A plain refresh (return, host update) that fails keeps the loaded thread and logs: RN shows a thread with a detail
  whatever its resync reports (`threadContentPresentation.ts:23-25`). "Saved, but failed to refresh thread" stays for
  refreshes after a save.
- P14A-02: the `-goat-preview-demo` launch keeps the build's identity (`GoatPreviewDemoLaunch.identity()`).
- Red: the new suites failed to compile first. Three mutations fail their tests: the demo identity back to `.preview`,
  no visit on open, and the return refresh with the after-save message.
- Review round 1 (Codex gpt-6.1-terra xhigh) FAIL, fixed:
  - P1: the live client does not serve the Threads lane's read call yet (#6728 lists it), so a live visit never
    reached the host. The tracker now stops when the client does not report `markRead` in its lifecycle calls, as the
    Threads tab hides its read actions then. Live visits start once the live client serves the call; that is the
    Threads lane's work.
  - P2: a snooze that ends while the thread is shown is visited at the wake at once (RN `threadVisitTracker.ts:8-27`).
  - P2: a thread load no longer replaces the claimed surface: the live client keeps `focusedThreadSurface`, and
    `loadThreadDetail` uses it while set (`S1LiveFocusSurfaceTests`, red without the change).
  - P2: the return signature also follows the last message's tool calls and whether a run is working.
  - P2, not changed: a visit that only clears Woke leaves the Threads summaries equal, so a mounted list reloads its
    row data only when the thread screen pops (#6728). On the iPad split view the list stays mounted; for the Threads lane.

## Discarded draft and the iPad Threads tab (trunk f6a8795b88, branch `goat2_nt_ios_s1_draft_memory`)

- P16N-01: in columns, the Threads tab reopens its remembered page (RN `workspace-tab-navigation.ts:148-161`). A
  discarded draft stayed remembered and came back on the next return to Threads. `GoatNavigator.forgetRemembered(where:)`
  drops it; the New task lane's discard handler calls it (one line in `NewTaskDestinations.swift`). Sending a draft opens
  its thread, which replaces the remembered page already. Test: `S1DraftMemoryTests` (red before the change).

## Threads project filter selected state (trunk 57b4a7e21b, branch `goat2_nt_ios_s1_filter_selected`)

- P19Q-02: RN marks the project filter selected while a project filters (`ListFilterMenu.tsx:18`,
  `ThreadListFilters.tsx:394`). Both native variants (menu up to eight projects, sheet button above) now add
  `.isSelected` then; the chip's look already followed it. Hook in the Threads lane's `ThreadsFilterRow.swift`.
- NOT RUN: a check of the trait. A hosted UIKit walk did not expose the control reliably (the menu form showed only its
  chip text, the sheet form nothing), and Phone Use reports the control's value ("goat") but not its traits. The
  keeper or the Threads lane can confirm with VoiceOver or Accessibility Inspector.
