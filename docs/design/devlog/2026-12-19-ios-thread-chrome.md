# Native iOS thread chrome (TICKET-07)

## Goal
The native iOS thread screen's nav bar matches RN: back, the thread title, then Git, Files, Terminal and the Thread
actions ellipsis on a phone (Files, Git, Terminal menu on an iPad split view), with RN's Git menu and Thread actions
menu, Find in thread and the Board sheet. The fabricated second bar of Diff / Files / Terminal / PRs capsules is gone.

## Baseline & Audit Evidence
- Baseline: `goat2_native_ios_trunk` at e7a04deceb (2026-12-19), merged up to 515bb36fae.
- Observed (read): `apps/mobile-ios/Sources/Features/Thread/ThreadDetailView.swift:100-185` at e7a04deceb rendered the capsule strip and
  presented Diff, Files, Terminal and PRs as sheets.
- RN truth at origin/goat2 65516bca12: `ThreadGitControls.tsx:443-519`, `ThreadHeader.tsx:55-134`,
  `useThreadHeaderOptions.tsx:37-50,126-142`, `ThreadRouteScreen.tsx:616-623,952-1005,1228-1244`,
  `packages/goat2-client/runtime/state/gitActions.ts:119-338`, `MobileBoardSheet.tsx:39-90`, `ConversationFindBar.tsx:136-239`.
- Observed (read): `@react-navigation/native-stack` 7.21.0 `useHeaderConfigProps.tsx:397-401` reverses `headerRightItems` before
  UIKit, so RN's array order is the visual order.
- Pass-2 rows: U3-34 as written is false (RN shows Load older inside the second row whenever `older.hasMore`); the real delta
  was the row gate. U3-35 and U3-36 confirmed against the trunk files.

## Decisions
- Destinations are closures (`ThreadChromeDestinations`); the thread screen presents only Find and Board. A control whose
  destination is not wired stays out of the toolbar; `ThreadHeaderLogic.waitingDestinations` names it (brief: no dead buttons).
- Header data is a new client call `loadThreadChrome(threadID:)`; unbound clients throw `coreBindingNotAttached` and the
  header keeps RN's loading state (git status "Checking status").
- The Git quick-action rules are ported to Swift (`ThreadGitMenuModel.swift`); the iOS package links no client FFI today.
- Floating control: lane 12B's types are canonical (coordinator ruling 2026-12-19); this lane mounts it after 12B reaches
  the trunk. `JumpToBottomPill` stays until then.
- Copy thread needs the composer-context clipboard contract; it is a destination, waiting on its owner.
- Header items are tinted with the palette ink: RN's native-stack tints iOS header items with the theme's primary, which GOAT sets to
  `--color-primary-text` (`useHeaderConfigProps.tsx:247-248`, `useMobileNavigationTheme.ts:16`); the app root's blue focus tint must not reach them.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_nt_ios_s6_thread_chrome | s6 thread chrome | PR #6524 to goat2_native_ios_trunk | see the PR head (2026-12-19) |

## Verification Proofs
- Observed, 7444c63705, a second Mac, run relayed by the coordinator (Xcode 27.0): `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0;
  `swift test --filter 'ThreadChrome|Wave11C|NativeDesignGate|ThreadDetail'` 66 executed, 2 skipped, 0 failures; `xcodebuild -scheme GoatMobileiOS`
  for the generic iOS Simulator with warnings as errors: BUILD SUCCEEDED; check-discipline 0 findings.
- Observed, 362a747389, the lane machine with Xcode 27.3: the same build exit 0; full `swift test` 428 executed, 5 skipped,
  0 failures; filtered suites 66 executed, 2 skipped, 0 failures; iOS Simulator build with warnings as errors BUILD SUCCEEDED; check-discipline
  0 findings; `ThreadChromeSnapshotTests` on GOAT Dev iPhone 1 executed, 0 failures (four headless PNGs).
- Observed: pure logic tests through a swiftc harness, 29 run, 0 failures; three mutations of RN rules each turn tests red.
- Headless capture limits (observed): host-less XCTest has no render server, so `drawHierarchy` draws black and `CALayer.render(in:)` skips
  iOS 26 glass, vibrancy and the scroll-edge effect. Light toolbar glyphs come out pale whatever the tint, and feed text shows through
  the iPhone bar. The first upload's empty iPhone feed was a render-timing gap, fixed by a second layout pass.
- NOT RUN: simulator captures of the app and its open menus (no xcodegen on the lane machine; the trunk keeper captures after merge).

## Open Gaps
1. Simulator captures of the header and open menus after merge (trunk keeper).
2. Map destinations to the shell navigator's routes when goat2_nt_ios_s1_shell_nav reaches the trunk.
3. Mount lane 12B's floating control and build its status label when goat2_wave12b_ios_agent_awareness_triggers lands.
4. Find bar Load older and Search history wait on the feed lane's history paging (U3-31).
5. `ThreadBoardScreenView.swift` is over the 600-line cap on the trunk (733 lines, 722 after this change).


## 2026-12-19 pass-3 slice D
- Folded: P3D-03 (split order follows RN's regular size class and 600pt usable window width; one-tap Terminal stays on iPhone),
  P3D-04 (split leading New task, back chevron hidden in split), P3D-05 (placeholder "Find in thread"), P3D-06 (Search history for local
  threads, a destination), P3D-08 / P3D-09 (RN's quick-action alerts), P3D-10 (Board header is "Board" and Close only), P3D-11 (Board card at
  most 880 wide on a window at least 600 wide, iOS 18 fitted form sizing).
- P3D-02: RN shows the same "Checking status" / disabled "Commit" while git status is unknown or the host is unreachable
  (`ThreadGitControls.tsx:42-44`, `gitActions.ts:129-136`); the gap is data from a bound client (`loadThreadChrome(threadID:)`).
- Still open: P3D-01 (shell navigator not on the trunk at 7a72e94220), P3D-07 (lane 12B).
- Observed at the head of this note: full swift test 433 executed, 5 skipped, 0 failures; filtered 71 / 2 / 0; iOS Simulator build with
  warnings as errors BUILD SUCCEEDED; snapshot test 1 / 0.

## 2026-12-19 navigator wiring
- Merged the trunk with the shell navigator (#6525, caa2c82fcc). `ThreadDetailView` now gets
  `ThreadChromeDestinations.routed(through:thread:)` from `WorkspaceRouteRegistrations.swift`; each control exists while
  `navigator.canOpen(<route>)` is true (New task: `registry.canDraw(.thread(.draft))`). Trunk registers only `.thread` (existing
  threads), so routed controls stay hidden until their lanes register ThreadFiles, ThreadTerminal, ThreadReview, GitOverview.
- Observed: full swift test 635 executed, 8 skipped, 0 failures; filtered 93 / 2 / 0; iOS Simulator build with warnings as errors
  BUILD SUCCEEDED; discipline 0; snapshot 1 / 0.
