# P18A-13 inline attachment IDs

Base: d77ea64bdb1. RN reference: 262794c8b540 `apps/mobile/src/features/threads/thread-feed/renderMessageEntry.tsx` and `packages/shared/src/composerContextReferences.ts`.

The page and feed projections intersect each message's context records with its text references and carry the resulting attachment IDs, including image IDs, through message copies and feed dates. The Swift closed-fence scanner is line based; unlike RN's Markdown parser it does not model nested block boundaries exactly.

Red: f69d1f369a, `swift test -j 4 -Xswiftc -warnings-as-errors --filter InlineAttachmentProjectionTests`: one test, three behavioral failures (empty sets). Verification after fix: same focused command; see lane report for final result.

NOT RUN: device, Release build, full QA, optional CI, PR (outside assigned scope).
