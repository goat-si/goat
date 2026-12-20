# Central iOS QA round 2

## Goal and baseline

Round 1 on `329523469a8f97dc4464b23f5a4976558b1598a2` reported covered toolbar targets, missing thread labels, clipped pending cards, missing provider marks, gray list floors and missing Settings search. This local pass covers the app, Preview records, interaction state and regression tests.

## Decisions

- Keep native Back and the four trailing actions. Budget the leading label against their width. Exclude navigation touches from feed gestures and bound the card hit region.
- The RN reference shows approval only. The Round 2 request takes precedence for simultaneous requests. Keep approval feedback visible above the keyboard while the cards scroll. A question alone retains its dedicated input.
- Supply the missing Preview driver IDs, keep unknown drivers unmarked and scope the white canvas to Threads and Inbox. Search the visible Settings routes within the existing scope.
- Mount headless controls in an offscreen AppKit host to exercise real focus bindings. Keep note drafts in memory per hub and enforce the selected hub's edit flag in the model.

## Verification

On `goat2_ios_b1_local_d77ea64b` from `apps/mobile-ios`, `swift test -j 2 -Xswiftc -warnings-as-errors --filter 'S8P11|S8KeyboardColumnTests|ThreadChromeLogicTests|ThreadGitProgressOverlayTests|Wave2B|Wave2C|NewTaskMemoryBotParityTests|ThreadsPassNineTests|Wave3AHomeTabsParityTests|SettingsHubModelTests'` ran 123 XCTest cases including 7 platform skips, 0 failures, plus 12 Swift Testing passes. The Notes boundary test first failed six assertions. All five FocusState warnings disappeared. The web lint scripts do not cover SwiftUI.

## Open gaps

NOT RUN: Round 2 device interactions and visual comparison, VoiceOver, complete test suite, live host and CI. The coordinator checks the installed build. Live provider snapshots have no authoritative server update flag. Keep unknown freshness closed for machine-detail sign-in. Notes has no host persistence.
