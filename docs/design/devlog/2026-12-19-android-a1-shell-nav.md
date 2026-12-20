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

Branch `goat2_nt_android_a1_shell_dock`, merged with `goat2_native_android_trunk` through stage_5 (`5b72dce879`:
A2 fleet components, A4 look, A5 pairing, A7 pull requests, A8 Git/Notes/Media, A10 adaptive root, A12 rich renderers,
A13 usage, 11F, 12F2 Settings and GOAT Bot, devCutover flavor) and lane A9's head `3264400627` (new-thread drafts;
#6562 lands first and replaces these copies). Behavior per RN Android, look per the native iOS app through lane A4's
shared components.

- Shell: launch on Bots with one tab state; lane A10's `AdaptiveWorkspaceRoot` mounted (one thread screen at every
  width; the old rail, split and second `ThreadDetailScreen` deleted); retained tab panes with per-pane Back; headers
  drawn inside their panes; hidden panes draw no sheet window; tab lists clear the floating dock; Back cancels a
  Threads search before Bots; unsent drafts held in the activity-scoped holder.
- Chrome on A4's components: `GoatFloatingDockLayout` + `GoatCapsuleDock` (RN composer row), `GoatTabHeader` +
  `GoatAccountAvatarButton`, sheet grabber, radius and fill; the account menu card keeps RN Android's opaque card fill.
- Account menu: the avatar opens it; each row shows only while its route is registered (Pull requests, Usage,
  Settings, Pair a machine, Account, Paired hosts); modal for TalkBack; taps on the card keep it open.
- No substitutes: a bot card opens GoatBot; pairing buttons, Library sections and the composer hide while their route
  is unregistered; Library "Pair another machine" passes `ConnectHubIntent.ADD_SERVER`.
- Navigation: cards start below the status bar once; a second registration of one route throws in debug and tests;
  Back asks `removalBlocked` before popping any presentation; links from cold start and `onNewIntent` use RN's three
  schemes plus `BuildConfig.APP_SCHEME` (all four flavors); Settings-page links and rows open over the Settings list
  when it is registered; phones locked to portrait; 11F's dictation control wraps the root with a floor above the
  dock; A12's artifact notice overlays the root.
- Red first (observed): bot card, hidden sheet, avatar substitute, card status-bar inset, Library add-server,
  duplicate registration, per-flavor scheme, Threads search Back, dock clearance, artifact notice mount, guarded card
  Back, menu header tap. NOT RUN individually: the draft-recreation red (the scenario sits after an earlier failing
  one in the same method).
- Waiting on other lanes: Threads search mode and Bots/Inbox/Library header slots (A2), fleet filtering and the one
  shared fleet store (A2 #6663), New terminal (A2's Terminals filter and the terminal lane's launcher), the QR
  approval launcher (12G mount), host stream sources for the 11F preview routes (live client).
- NOT RUN: emulator capture (no Android emulator on the lane machine; evidence is headless Robolectric).

## B1 isolated recovery, 2026-12-20

Recovered eb80045514 on Android e04c94bd3f without merging trunks. The activity and Compose share the same
navigator and destination registry. Cold and warm links use one queue (RN 262794c8b540 App.tsx:263-296).
The legacy activity fallback runs after the tab and destination handlers (WorkspaceRootScreen.android.tsx:84-94).
The split host supplies entry keys and guards for sheets and opaque entries. The QR provider and Android signer
come from 12G 9daf1813f9, with repository adapters limited to the baseline's operations. The live client must
implement the cloud approval calls before a real approval can complete.

A09 477247343b owns the catalog and draft screens. The shared dock, rail and keyboard action checks capability
on every tap and passes the Threads machine filter and current thread to the catalog action
(AdaptiveWorkspaceLayout.tsx:504-566). Only clients without catalog support use createThread.
A02 c6ceb5f237 provides fleet selection before tab state creation. A02 owns tab titles, filters and trailing actions.
Stage 13's live transport stays on its own branch.

At 944cc2e67b the two focused root and split test classes had four failures in five tests. The absent QR launcher,
split card and sheet guards and API 30 Back were reproduced. The combined run exposed a missed tablet
dismissal during composition. The split router now checks the guard during Back dispatch.

At e5955d7db4 the focused :app:testPreviewDebugUnitTest selection passed 33 tests across ten classes with
zero errors, failures or skips. This includes the workspace root, split router, QR launcher, registration,
fleet scope, shell rules, Usage navigation, catalog capability, list filters and M3 link guard case.
The discipline check against e04c94bd3f reported zero findings.

NOT RUN: Full gate, contact sheets and emulator. Central QA should cold-launch Light on Android 15, open
M3-B and the linked PR 6537, compare header clearance after Dark recreation, and verify both layouts for
pairing cancellation, QR presentation, new-thread routing, fleet filters, and link delivery.
