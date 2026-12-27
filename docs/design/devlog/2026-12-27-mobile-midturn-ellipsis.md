# Mobile: no lone ellipsis under mid-turn commentary

## Goal

In a multi-tool turn, the short commentary a model writes between tool calls flows straight into the next tool row on iOS and Android.
Only the settled last reply of a turn keeps its footer (Copy, Fork, Read, the ellipsis menu and the time). Person messages and Bot Chat
stay as they are. The words of a mid-turn reply stay selectable, and their actions stay reachable without the ellipsis.

## Baseline & Audit Evidence

- Baseline: `2254122407` (branch base on `goat2`).
- Reported (owner, real iPhone screenshots): every mid-turn commentary blurb ended in a lone ellipsis on its own line.
- Observed, iOS: `ThreadMessageCardView.flatCanvasBody` drew `moreMenu(..., isBelowWords: true)` under every finished message without a
  footer, which covered mid-turn replies and system messages (`apps/mobile-ios/Sources/Features/Threads/Detail/ThreadMessageComponents.swift`
  at `2254122407`, the `else if !message.isStreaming` branch).
- Observed, Android: `ThreadAssistantMessageRow` drew `MessageMoreButton` when `footer == null` (`hasOnlyMenu`), for mid-turn replies and
  system rows alike (`apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/detail/ThreadMessageRows.kt` at `2254122407`).
- Observed (iOS simulator, base sources): VoiceOver found no custom actions on the words of a mid-turn reply. The SwiftUI
  `accessibilityAction(named:)` modifiers sit around a UIKit text view, where VoiceOver does not see them (the reason
  `MessageBubbleMenu.accessibilityActions` exists for Bot Chat). The lone ellipsis was the only way VoiceOver reached those actions.

## Decisions

- Owner: remove the lone ellipsis on both platforms. Keep the footer of the settled last reply, person messages and Bot Chat unchanged.
- Lane: system messages without a footer lose the lone ellipsis too. Both platforms draw them on the same path as a mid-turn reply.
- Lane: a message without a footer reuses the existing pattern for a message without an ellipsis, so its actions stay reachable.
  - iOS sets `messageBubbleMenu` on the words (Copy, Select text, Share, Quote reply, Report a problem). The edit menu of selected words
    gets "Message actions", and VoiceOver gets the same actions on the text view. Read aloud, Fork and Read have no bubble counterpart and
    stay in the footer of the last reply.
  - Android provides `LocalMessageMenu` (the selection toolbar shows "Message actions") and a TalkBack custom action "Message actions" on
    the row. Both open the thread's existing message menu, anchored under the words.
- Lane: `MessageMoreMenu.isBelowWords` lost its last caller and was removed. `GoatBotShareSheet` went from private to internal so a
  thread message can share without the menu's ShareLink.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/mobile-remove-midturn-ellipsis` | mobile fix lane | iOS + Android row change, tests | see PR (2026-12-27) |

## Verification Proofs

All on mac-studio, 2026-12-27.

- Fail-first on base sources with the new tests:
  - iOS `Build32InlineSelectionTests`: 4 failures (4 menus instead of 3, an ellipsis right under the words, no VoiceOver actions, a system
    message with 1 menu). The settled footer test passed on base.
  - Android `Beta33InlineSelectionTest`: 2 failures, each "only the prompt has a menu button ... expected 1 but was 2".
- iOS simulator (GOAT Dev iPhone, `xcodebuild test-without-building` under `with-sim-lock.sh`): 152 tests across the thread menu,
  selection, footer, feed and Bot Chat suites. The only failures are four Bot Chat tests that fail the same way on base sources
  (`GoatBotBubbleGroupTests` x3 and `Build32InlineSelectionTests.testALongSelectionIsQuotedInFull`, which expect a menu without
  "Report a problem" or an older artifact card layout).
- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0, 0 warnings. Focused `swift test` (macOS): 198 tests, 0 failures, 3 skipped.
- `xcodebuild build -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`: exit 0.
- Android, 14 thread feed, selection, bot bubble and branching classes: `testPreviewDebugUnitTest` 226/226 and
  `testProductionDebugUnitTest` 226/226. `contactSheetPreviewDebug` `QuotedReplyRenderTest` passes.
  `compilePreviewReleaseKotlin` and `compileProductionReleaseKotlin`: exit 0.
- Existing tests updated for the new layout: `Beta29ScrollComposerStabilityTest` needs 30 one-line steps (was 12) for its scroll to end
  among them, `QuotedReplyRenderTest` opens the first "Message actions", and a source check in `Build20NewTaskBotMenusW5BTests` greps the type name.
- NOT RUN: `RichContentEvidenceTest` green. It fails at "Thread unavailable" on base sources and with this change alike (artifact viewer,
  unrelated).
- NOT RUN: a live TalkBack or VoiceOver pass on a device. The custom actions are proven in Robolectric and on the UIKit text view.

## Open Gaps

- Four Bot Chat iOS tests and `RichContentEvidenceTest` fail on `goat2` before this change. They belong to their own follow-up.
