# 2026-12-19 — Android lane A1: shell and navigation

## Goal

Port the React Native app's root-stack navigation and the phone workspace shell to the native Android app
(`apps/mobile-android`) with zero UX difference from RN's Android variant (`origin/goat2` `apps/mobile/src/**`)
and Material 3 look. Two pull requests into `goat2_native_android_trunk`: the route table and navigator first,
then the shell (dock, account menu, tab headers, Back, links, rotation, portrait lock).

## Baseline

- Base: `goat2_native_android_trunk` `627b50bee6` (observed: remote-tracking ref when the lane started).
- iOS counterpart read for names: `goat2_nt_ios_s1_shell_nav` `8c2afd4412`, `apps/mobile-ios/Sources/Navigation/*`.
- Tickets: pass-1 7c shell tickets (TICKET-01..06, 15..17) and pass-2 U1 rows (40).

## Part 1: route table, navigator and stack host

Branch `goat2_nt_android_a1_shell_nav`, commits `719af1474b`, `f4b1564e02`.

- `app/src/main/java/si/goat/mobile/navigation/`: `GoatRouteName` (100 RN names), `GoatRoute` and params,
  `GoatRouteTable` (Android presentation of every route from `Stack.tsx`, detents from
  `native/sheet-surface.ts:8-11`), `GoatDestinationRegistry`, `GoatNavigationState` (held by
  `GoatShellViewModel`), `GoatNavigator`, `GoatLinkMatcher` and `GoatDeepLink` (`lib/appLinking.ts`,
  `App.tsx:231-257`), `GoatNavigationHost`, `GoatDetentSheet`, `GoatBackRouter`.
- Decisions:
  - `navigate` follows React Navigation 7.6.5's StackRouter: a route named like the focused one updates its
    params, any other name is pushed (observed in the router source). `push` and `replace` are separate
    (`ThreadFilesRouteScreen.tsx:420-427` uses both).
  - Navigation state lives in an activity ViewModel: it survives rotation and system dark-mode recreation and
    dies with the process, matching RN (no navigation persistence, `App.tsx:451`).
  - Material 3 1.3's `ModalBottomSheet` has one fixed half-height partial state, so RN's detents use a Material
    styled sheet on `AnchoredDraggableState`.
  - Back goes through one router with a dispatcher per stack entry and one for Home. A plain host BackHandler
    lost to a page that composed first after recreation (code review round 1); the regression scenario
    failed on `719af1474b` and passes on `f4b1564e02`.
  - Compose Robolectric tests need their own sandbox per class: Compose's main dispatcher keeps the first
    test's Choreographer, so the new test runs on SDK 35 and keeps its scenarios in one test method.
- Reviews: plan audit two rounds and code review two rounds, Codex `gpt-6.1-terra` xhigh; code review round 2 PASS.
- Proof (observed, head `f4b1564e02`, fresh `--rerun`): `:app:testPreviewDebugUnitTest` 281 tests 0 failed,
  `:app:testDevDebugUnitTest` 279 0 failed, `:app:testProductionDebugUnitTest` 279 0 failed,
  `:app:assemblePreviewDebug` passed, `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: emulator capture (no Android emulator on the lane machine; evidence is headless Robolectric).
- Open: the pull request could not be opened because `goat2_native_android_trunk` was not on origin
  (`base_not_found`, 2026-12-19 09:50 KST); asked the coordinator.

## Part 2: shell per RN Android

Branch `goat2_nt_android_a1_shell_dock`, merged with `goat2_native_android_trunk` up to `68a463f0a3` (A2 fleet,
A4 look, A5 pairing, A9 drafts, A10 adaptive root, 11F, 12F hub). Look per the owner change of 2026-12-19: the
native iOS trunk's shapes, drawn by lane A4's shared components; behavior per RN Android.

- Shell: launch on Bots with one tab state (`navigator.selectedTab`); the floating dock with RN's composer row
  (Message GOAT, New thread through lane A9's `startNewTask`, New terminal) through A4's `GoatCapsuleDock`; tab
  headers through A4's `GoatTabHeader`, each drawn inside its retained tab pane so a header's own Back handler
  (Threads search) runs before the return to Bots; the account menu with RN's rows, each shown only while its route
  is registered; retained tab panes (`WorkspaceTabPanes`) whose hidden panes draw no sheet window
  (`LocalWorkspacePaneVisible`); links from cold start and `onNewIntent`; Settings registered to 12F's hub;
  phones locked to portrait; A10's `AdaptiveWorkspaceRoot` mounted, one thread screen at every width.
- Entry points without a registered RN route are hidden or not tap targets, never a substitute: pairing buttons
  (until A5 registered Add Environment), bot cards (until GoatBot registers), Library sections other than Pull
  Requests (RN's Library has no Archive section, `LibraryTabScreen.tsx:383-385`).
- Coordinator fixes (emulator walk of `77e359b447`): bot cards open GoatBot or nothing; the avatar opens the
  account menu; a pushed card starts below the status bar once (`GoatNavigationHost`, so A5's Change machine
  header no longer sits under the clock and no page is padded twice).
- Pass 4: N5-103 and N5-104 hold on this branch; N5-105 shell part (Library "Pair another machine" passes intent
  add-server); N5-304 registry part (a second registration of one route throws in debug and tests).
- Decisions:
  - The dock, the header and the menu card come from A4's components; this lane keeps RN behavior only. An earlier
    opaque fill on this branch is gone with its surface; A4's surface keeps a screen-color underlay for contrast.
  - The shell provides its fleet selection to tab bodies (`LocalWorkspaceFleet`); filtering by it is A2's.
  - Threads search and its Back sequence are A2's header slot; the hook (header inside the pane) is in place.
- Red first (observed): bot card and hidden sheet (`WorkspaceShellScenarios`), avatar substitute put back (fails at
  "Change machine"), card status-bar inset (top 0 under a 63 px status bar), Library add-server (lands on Change
  machine), duplicate registration (nothing thrown).
- NOT RUN: emulator capture (no Android emulator on the lane machine; evidence is headless Robolectric); live host
  pairing.
