# I07 pending question focus

Base d77ea64bdb1a4eec3fa8c98870e8d079c26c6036 includes the S6 reserve. Merge 2346a6f75e brings in #6765 at 2daff54538629690c96ea5a78048a18ea5f5a965 on a separate branch. No edits to the open PR or shared bootstrap.

## Plan and audit

- P19Q-03. Moving to View PR covers the thread. Release the custom answer's focus on disappearance without clearing the draft. Cover a mount, disappear and return in a SwiftUI host. RN 262794c8b540 pushes the PR at apps/mobile/src/native/useOpenPullRequest.ts:38-41. CustomAnswerInput.tsx:24-34 has no automatic refocus. Dropping focus on return is the coordinator's UIKit inference.
- P19Q-04. Inside the scroll view give the plain text rows their own hit area. Leave the options, input, collapse, submit and feed hit targets independent. RN apps/mobile/src/features/threads/PendingUserInputCard.tsx:165-202 and origin/dev bd37d35b33 at the same path, line 199, use handled taps. Keep the feed's composer-only blur and answer reveal.
- Run focused Swift tests for focus lifecycle, text taps, feed and the recovered pending list. Check missing live-client calls at the pinned base. Device and integration QA are centralized.
