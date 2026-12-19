# 2026-12-19 · goat2_nt_android_a12b_renderer_followups

Lane A12, second PR. Base `origin/goat2_native_android_trunk` at `9983a66ffe` (the merge of #6585).

## Scope

Parity rows N9-102, N9-103, N9-104, N9-105 (pass 8) and N10-201 (pass 9), plus the coordinator's question about the
two ZIP plurals.

## Plan

| Row | Files | RN truth |
|---|---|---|
| N9-105 file rows that cannot open | media/AttachmentRowInteraction.kt, MessageAttachmentList.kt, AudioAttachmentViews.kt | thread-feed/MessageAttachments.tsx:117-138,185-194 |
| N9-103 attachment route params | navigation/GoatRoute.kt, GoatLinkMatcher.kt, media/AttachmentFileScreen.kt, AttachmentFileViewer.kt | files/AttachmentFileScreen.tsx:41-70, MessageAttachments.tsx:131-138 |
| N9-102 ZIP Add to chat | media/AttachmentDraftTarget.kt, ZipEntryPreviewView.kt, ZipArchiveView.kt, NewTaskAttachmentSource.kt, RichContentDestinations.kt | files/ZipArchiveView.tsx:623-651,762-768,813-822, AttachmentFileScreen.tsx:251-266 |
| N9-104 inline math | math/InlineMath.kt, NativeMathBlock.kt, markdown/RichMarkdownInline.kt, RichMarkdownDocument.kt | native/EnrichedMarkdownText.tsx:314-317 (md4c latexMath) |
| N10-201 thread link resolution | markdown/ThreadLinkResolver.kt, RichMarkdownDocument.kt, core/GoatRichContentHost.kt, RichContentScope.kt | lib/mobileThreadLinks.ts:52-118, thread-feed/useThreadFeedMarkdown.tsx:154-195 |

## Results

Code head `89f55180c5`.

- One commit per row, each with tests. On the base `9983a66ffe` every new test fails to compile, because the API it
  tests does not exist there. The ZIP plurals test pins existing strings and passes on the base.
- Review: one Codex `gpt-6.1-terra` (high) reviewer, none of whose code is here. Round 1 FAIL with two P1s (empty
  held thread refs and no draft targets in the running app). Round 2 PASS: both withdrawn as hand-offs to the core
  binding and lanes A3, A8 and A9.
- Decisions:
  - The attachment route parameter is `fileName`, since `GoatRoute` already has `name` (the route name). Links still
    read RN's `name` query key.
  - "Add to chat" writes through an `AttachmentDraftTarget` that the draft's owner supplies. A12 cannot write into
    the composer (A3, A8) or the new-thread draft (A9), and the action stays hidden without a target, as RN hides it
    when `canAddToChat` is false.
  - Thread links resolve against `GoatRichContentHost.heldThreadRefs()` (default empty) and
    `RichContentScope.placeTurnThread` (default null). With neither, a link opens the id in its environment, as on the
    trunk and as RN does with no matching ref.
  - RN has "More than one machine has a thread with this id." and "This app can't tell which machine this thread runs
    on." only in English. I translated both for the eight other locales, using RN's own words for machine and thread.
  - The ZIP plurals stay Android-only. Both catalog parity tests compare `<string>` entries, the iOS catalog has no
    plural variations (its schema test wants one string per locale), and iOS has no ZIP browser. The filter
    placeholder is a plural on purpose. RN has "Filter 1 file" and "Filter {count} files" (ZipArchiveView.tsx:475-476).
- Proof (observed at `3a67202465`, code identical to the head apart from the evidence test, with `CI=true`):
  `:app:assemblePreviewDebug :app:testPreviewDebugUnitTest :app:testDevDebugUnitTest :app:testProductionDebugUnitTest`
  passed, 1,491 tests per variant, 0 failed, 6 skipped (trunk headless renders).
  `:app:contactSheetPreviewDebug --tests '*RichContentEvidenceTest'` passed at `89f55180c5` (40 PNGs and two
  contact sheets). `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` 0 findings.
- Disk: free space stayed near 40 GiB. Build output is removed after each gate.
- Open: the hooks listed in the PR body (core binding: `heldThreadRefs`; A3: `placeTurnThread`; A3/A8 and A9: draft
  targets).
