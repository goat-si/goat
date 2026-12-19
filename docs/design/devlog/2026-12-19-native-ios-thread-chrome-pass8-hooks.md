# Native iOS thread chrome: pass-8 hooks

Branch `goat2_nt_ios_s6f_chrome_hooks`, base `goat2_native_ios_trunk` at `106f40ee36`. Rows: P7T1b-05 (this lane's half), P8B1-03 and P8B1-11 (the thread screen's half), and View PR from the thread header.

## What changed

- The thread header's Git quick action, Pull and the default-branch confirmation run through the Git lane's `ThreadGitChromeBridge.actions` (`Features/Workspace/ThreadChromeDestinations+Navigator.swift`). `WorkspaceRouteRegistrations` passes the workspace client.
- View PR opens the in-app `.pullRequest` route through `PullRequestLinkParser`, once the chrome snapshot names the thread's project. RN reads `thread.projectId` in `useOpenPullRequest.ts`. `ThreadChromeSnapshot.projectId` is new, nil by default, and the Preview client sets it.
- Git stays in the bar only while one of its menu rows can run, using `ThreadGitChromeBridge.hasActionableGitMenuEntry` (`ThreadHeaderLogic.gitMenuIsActionable`).
- `ThreadChromeViewModel.available` now includes `.gitQuickAction`, because the screen shows RN's quick-action alerts itself ("Choose a feature branch", "No open PR", `ThreadGitControls.tsx:242-279`). Before this, an enabled quick action that RN answers with an alert was dropped from the menu.
- The composer gets `onOpenBoard` (RN `ThreadComposer.tsx:373`, `board?.open`) and `onOpenSideChat`. RN opens the side chat on the parent's machine with `useOpenLinkedThread.ts:21-34`. Media Studio is left to the composer lane's #6652, which reads the navigator. `onOpenStatus`, `onFork` and `onClear` stay nil because native has no status sheet and no fork or clear client call, so their rows stay hidden.

## Proof

- Red-first: with the six behaviors reverted, `swift test --filter ThreadChromeHooksTests` executed 6 tests with 13 failures, one or more in every test. With them restored it passed.
- A first version gated side chat on `canDraw(.thread(.existing))`. Drawing `.thread` builds the thread screen, which builds these destinations again, so `CutoverSQLiteAndRaceTests` crashed with signal 11 (a stack overflow, found with lldb). The gate is now the name check `canOpen(.thread)`, and `testRoutingFromInsideTheThreadScreensOwnBuilderDoesNotRecurse` failed on the old gate and passes now.
- `ThreadChromeLogicTests.testUnwiredDestinationsLeaveTheHeader` used to expect Git with nothing wired. It now expects the P7T1b-05 rule (Git hidden until a row can run, shown once Review is wired).

- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0. `swift test`: 1,601 XCTest executed, 33 skipped, 0 failures, plus 210 Swift Testing tests in 36 suites.

## Open

- Pull and Git action failures go to the Git lane's `ThreadGitActionFeedbackStore`, which only Review and the Git sheets display. RN also reports them from the thread screen (`showGitActionResult`, `use-selected-thread-git-actions.ts:410-436`).
- When no native destination exists, RN opens the PR URL in the browser (`useOpenPullRequest.ts`, `tryOpenEnvironmentUrl`). Native shows "Unable to open PR".
- Headless render limit: `CALayer.render(in:)` draws false vertical stubs on continuous-corner capsule borders, because SwiftUI lowers a capsule `strokeBorder` to a layer border. `ImageRenderer` and the device do not. This sits beside the two limits already known: toolbar Label items, and the system glass search field.
