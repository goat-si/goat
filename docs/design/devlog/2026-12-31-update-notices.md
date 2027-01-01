# Desktop update and startup notices

## 2026-12-31 · Roadmap

Base `fdf5020d277546f37dc11bd88f3a2c9fbf56e843` on `goat2_update-notices`.
The demo workspace showed both a ready row and rail count, then a separate completion toast.
At GOAT 1 `916b5ccc1b2`, `apps/web/src/components/sidebar/SidebarUpdatePill.tsx:390-412,504`
kept local restart and fleet updates accessible.

1. Move readiness and completion to the update control. Preserve installation confirmation inside the working screen boundary.
   Plan review found that `apps/desktop/src/main.ts:221-222` separates popouts from main windows.
   Include popouts only in updater broadcasts and verify the independent offline entry before removing the rows.
2. Move the cleanup preview to Inbox. Require an explicit review before marking the matching preview seen.
3. Include remote critical disk readings in the status banner before removing foreground toasts. Preserve system preferences and scoped storage settings.

NOT RUN: product checks at roadmap stage. Each implementation records its own results.

## Update controls

The isolated demo with a desktop bridge showed the new dialog with the old row still present in collapsed and Settings layouts. It also opened in a rail-less popout and with a stopped local host. The old rows and applied toast were then removed. The popout uses its existing title bar to keep the composer clear. The working workspace still confirms the installation. Its receipt supplies release notes, with a version-specific release link for empty notes.

The two changed trigger expectations failed in both unit projects on the original behavior. The first implementation passed 81 web checks and 13 desktop updater checks. Final head results belong in the PR.
NOT RUN: packaged relaunch or installation on a live app. Verification uses the isolated demo and updater tests.

Pre-PR review on `bcef9f9a91d0` found a missed draft veto. An isolated target selection probe failed with only the main window, then passed with main and popout included and an unrelated URL excluded. Restart preparation, cancellation and updater broadcasts now select the same app windows. Snapshot and passkey broadcasts remain main-only. Both existing renderer draft tests passed, including a second renderer blocking restart and releasing the first.

## Ready prompt revision

The centered prompt at `3d4b7a3407251253ae58d8267b85ad5c4c2f8ea1` blocked the workspace.
Use the shared non-modal popover on trigger press. Position it to the right of the rail or offline button and under the title-bar button in a popout.
The extended restart test failed on the previous head and the first revision passed 81 focused web tests.
Browser inspection then showed that clicking the conversation can dismiss through focusout before outside-press. Restoring focus after that event preserved Tab exit through the focus guard. Rechecked the outside click, Enter, Escape and edge widths of 296, 320 and 385 CSS pixels.
NOT RUN: real install and packaged restart. Exact-head validation and screenshots are recorded on the PR.
