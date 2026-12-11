# Mobile review diff: code weight fallback and comment section title

Base: `origin/goat2` at `bb25a0a15b`. Branch `mobile/w3a-086-review-diff-weight-comment-title`.

## Problem

- iOS `ReviewDiffNativeStyle.resolve` (`apps/mobile/modules/goat-review-diff/ios/GoatReviewDiffView.swift`)
  fell back to `.bold` for code, line number, hunk, file header and file header meta weights. A style
  payload without those fields, or with a weight name the parser does not map, drew the code body bold.
  The JS adapters (`apps/mobile/src/features/review/nativeReviewDiffAdapter.ts`,
  `apps/mobile/src/features/files/nativeSourceFileAdapter.ts`) send `regular` for code and line
  numbers, `medium` hunks, `semibold` file headers, `bold` status and `medium` empty state, and the
  Android `DiffStyle.defaults` already use the same values. JS only sends named weights, so no numeric
  parsing was added.
- Both native views drew comment cards with a hardcoded English `Comment on <range>` title and ignored
  `commentSectionTitle`, which the review adapter fills from the comment's section. The JS comment card
  (`apps/mobile/src/features/review/ReviewCommentCard.tsx`) shows `<section title> · <range>`.

## Change

- iOS weight fallbacks now match the JS defaults listed above.
- `commentTitle` on the row type (Swift `ReviewDiffNativeRow`, Kotlin `DiffRow`) returns
  `<section title> · <range>` (or the section title alone without a range) and keeps
  `Comment on <range or "line">` only when JS sends no section title (pull request discussion rows).
  Both draw paths use it.

## Proof

- RED on `origin/goat2`: `bash apps/mobile/modules/goat-review-diff/tests/run-ios.sh` with the new
  checks in `tests/ios/main.swift` printed `Code text must fall back to regular, got 0.4000000059604645`
  (`UIFont.Weight.bold`); with the title checks added, compilation failed with
  `value of type 'ReviewDiffNativeRow' has no member 'commentTitle'`.
- GREEN: the same script passes all three suites (layout, anchors, geometry).
- `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets` and
  `node scripts/check-discipline.ts origin/goat2 HEAD` pass; the review and source file adapter unit
  tests pass.

NOT RUN: `bash apps/mobile/modules/goat-review-diff/tests/run-android.sh` (new
`ReviewDiffCommentTitleTest.kt`): the build Mac has no Gradle on PATH and no JDK ("Unable to locate a
Java Runtime").
NOT RUN: iOS Simulator and Android emulator run of the review sheet with a comment card.
