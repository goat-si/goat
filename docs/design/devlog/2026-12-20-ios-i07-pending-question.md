# I07 pending question focus

Base d77ea64bdb1a4eec3fa8c98870e8d079c26c6036 includes the S6 reserve. Merge 2346a6f75e brings in #6765 at 2daff54538629690c96ea5a78048a18ea5f5a965 on a separate branch. No edits to the open PR or shared bootstrap.

## Plan and audit

- P19Q-03. Moving to View PR covers the thread. Release the custom answer's focus on disappearance without clearing the draft. Cover a mount, disappear and return in a SwiftUI host. RN 262794c8b540 pushes the PR at apps/mobile/src/native/useOpenPullRequest.ts:38-41. CustomAnswerInput.tsx:24-34 has no automatic refocus. Dropping focus on return is the coordinator's UIKit inference.
- P19Q-04. Inside the scroll view give the plain text rows their own hit area. Leave the options, input, collapse, submit and feed hit targets independent. RN apps/mobile/src/features/threads/PendingUserInputCard.tsx:165-202 and origin/dev bd37d35b33 at the same path, line 199, use handled taps. Keep the feed's composer-only blur and answer reveal.
- Run focused Swift tests for focus lifecycle, text taps, feed and the recovered pending list. Check missing live-client calls at the pinned base. Device and integration QA are centralized.

## Proof and handoff

- Red 00b9031544 retained the question ID on both disappearance and return (two XCTest failures). Fix 768dd210e7 clears only the focus, with one hosted lifecycle test passing.
- Red f9093c6dd7 sent a click to the question text in isolation and saw zero close callbacks. Fix 4c0e3a789e installs the gesture on the prompt inside the scroll and tests that prompt directly to avoid reading SwiftUI environment values before installation. Both AppKit tests pass. These are focused component checks.
- SwiftPM with warnings as errors ran 34 tests with no failures or skips across I07PendingQuestionTests, S8P11ComposerBlurTests, S8P11KeyboardDismissTests, S8ThreadsPendingCreationTests, S8ThreadsPendingOutboxTests, S8ThreadsPendingServedTests, S8ThreadsPendingRowChromeTests, S8ThreadsEmptyHeaderTests and S8FollowupHeaderTitleTests.
- Live Unsent still needs pendingNewThreadCreations(), servesPendingNewThreadCreations, wait reason on NativeOutboxEntryRecord and goatPendingOutboxDidChange notifications. UniFFINativeClientBridge already maps the empty scope to nil. Preview covers the list, retry and delete. No live service was added for this existing pending-send UI.
- Central QA should type a custom answer in Keychain, open Git → View PR and return. The answer should remain, with keyboard closed. Refocus, tap feed and check the field stays visible. Tap plain question text and check dismissal. Retest pill padding, option selection, collapse, submit and the Unsent list with a queued task and a failed upload.
- NOT RUN: device, integrated QA, full suite and optional CI. These are centralized.
