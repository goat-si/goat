# I08 sent attachments

Native base d77ea64bdb1. RN reference 262794c8b540 at apps/mobile/src/features/threads/MessageAttachmentImage.tsx, thread-feed/MessageAttachments.tsx and thread-feed/renderMessageEntry.tsx.

## Delivery

- Route registration lives with the existing thread registration in NewTaskDestinations. The active thread and eligible loader reach the bubble from ThreadDetailView. The cutover wrapper checks the gate before reading bytes. An unresolved deferred client is never started by a capability query.
- LiveGoatCoreClient+SentAttachments.swift uses create_asset_url with the raw thread and attachment IDs, then fetches the returned asset via the owning paired machine's Pen HTTP identity. The host contract is exercised in crates/goat2-host/tests/attachment_upload.rs:322-341. The loader requires a direct paired host, an active socket and operation permission. Remote machine cards are excluded. The byte limit is 50 MiB and the response length must match the metadata.
- P19Q-01 and P18A-10 through P18A-13 cover image loading and retry, image gallery, PDF and file preview, file sharing, inline playback, message-scoped references and the 96 pt image strip. The system-message hook remains with S7. The inline record scanner has a documented nested Markdown fence limitation in 2026-12-20-p18a-inline-attachment-ids.md.

## Focused checks

- 653a4852c2 reproduced seven assertion failures across three tests for cancellation, missing Preview routing and encoded path validation. c034b057cb reproduced four failures for media dispatch and inline filtering. f69d1f369a reproduced missing context IDs. The earlier image worker's first test failed at compile time, and the standalone live helper did not run a red test.
- SwiftPM with warnings as errors ran 19 tests with zero failures and no skips in I08SentMediaTests, SentAttachmentLoaderTests, ThreadMessageAttachmentLoadingTests, ThreadMessageAttachmentsTests, InlineAttachmentProjectionTests and I08MediaPresentationTests. Live transport tests use the existing fake bridge.
- Central QA should open the Nightly image and PDF in Preview, then check a directly paired host with images, PDF, ordinary files, audio and video. Verify spinner, failure and Retry, gallery swiping, context-menu share and dismissal, inline playback, inline references with duplicate file cards suppressed, and disabled affordances without eligibility. Check disconnect, permission loss and machine switching during load.
- NOT RUN: paired host, device, full suite, optional CI and landing. Integration QA is centralized.
