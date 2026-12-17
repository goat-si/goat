# Mobile: bottom dock gone after returning from another app (IMG_3425)

Status: dock fix ready (branch, not pushed); the frozen screen in the same report is still unexplained.

## Report

A real iPhone came back to GOAT from another app (the status bar showed that app's back breadcrumb) on the
Bots tab, with no bottom dock, no keyboard on screen, and no response to any tap.

## Findings (base `2b6e3f9fdc`)

- On iPhone the dock has one off switch: `WorkspaceMuseDock` returns null while the keyboard is visible.
  `usesMuseDock` cannot flip on a portrait-only phone (`deriveLayout` never splits there), and
  `useNativeWorkspaceColumnsReady` never returns to false (metrics are never reset to null, the deadline is fixed
  at launch), so the workspace stack is not remounted back to its default tab by that path.
- keyboard-controller 1.22.8 clears its visible flag only on `keyboardDidHide`, which its iOS observer derives from
  UIKit `keyboardWillHide` (`KeyboardMovementObserver+Listeners.swift`, `src/module.ts`). iOS sends no
  `keyboardWillHide` when the app goes to the background with the keyboard up, and sends `keyboardWillShow`
  on return only while an input still holds focus. A chat popped or reset away in between leaves the flag true with
  no keyboard, and the dock stayed hidden until the next keyboard cycle.
- A warm link to a workspace tab resets the root stack to Home (`workspaceTabLinkAction`), and a cold relaunch
  after iOS ends the app in the background opens on Bots on a phone (`launchWorkspaceURL` restores a chat only
  with columns). Either fits the jump to Bots.
- Audited, not changed: `V5CardStackView` turns a screen `detached` as soon as the router drops it. If a reset
  (link, notification, a row tapped during Back) drops the card while UIKit is still running a native pop, RNS
  queues a second pop during that transition, because `isNativelyDismissed` is set only when the pop completes
  (`RNSStackScreenController.mm` `didMoveToParentViewController`). That is a possible cause of the
  frozen screen, but nothing in this report ties it to the freeze. Link handling does not wait for
  `AppState === "active"`; UIKit runs transitions normally while the app is visible and inactive.

## Change

`apps/mobile/src/features/workspace/workspace-dock-keyboard.ts`: the dock reads its own keyboard flag. It follows
keyboard-controller's show/hide events and counts a move to the background as the keyboard going away.
`WorkspaceMuseDock.tsx` uses it.

## Verification

- Red first: the new `WorkspaceMuseDock.test.tsx` case failed on the old dock exactly at the
  after-background check (line 526: expected true, got false), and passes with the change (9/9).
- `pnpm --filter @goat/mobile test`: 11605 passed, 1 failed (`WorkspaceTabHeader.test.tsx` "keeps the 44pt
  show-more face", the react-native mock lacks `StyleSheet`); it fails the same way on the untouched base.
- Mobile `tsc --noEmit`, oxlint on `features/workspace`, `git diff --check`: clean.
- NOT RUN: Release Hermes simulator QA. This Mac has no simctl; the coordinator runs it.
- NOT RUN: reproduction of the frozen screen on a device or simulator.

