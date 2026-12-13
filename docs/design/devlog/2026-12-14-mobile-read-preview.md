# Mobile file previews and a reader for completed replies

## 2026-12-14 · Baseline

Fetched `origin/goat2` at `02c9b890c6efc22a572b8b80541950448c49681c`.
Under `apps/mobile/src/features/files`, `ThreadFilesRouteScreen.tsx:108–117`
omits Markdown while `filePath.ts:132` already recognizes five extensions.
`ThreadFileScreen.folder.test.tsx:282` expects raw Markdown on open.
GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510` has the same default
in `ThreadFilesRouteScreen.tsx:99`. Its `ZipArchiveView.tsx:635` keeps HTML
as source to avoid loading siblings. Preserve that isolation in a text-only preview.

The primary native-backed view and RN fallback already have terminal-reply
footers in `apps/mobile/src/features/threads/threadFeedNativeRowMapper.ts:74–91`
and `thread-feed/renderMessageEntry.tsx:83–87,587–609`. The reader belongs
behind those checks. Reuse the existing visible reply text used by Copy.
The initial threshold of 800 characters is a design choice.

Observed 24 passing tests on the baseline with
`pnpm --filter @goat/mobile test --maxWorkers=4 ThreadFileScreen.folder.test.tsx ZipArchiveView.test.tsx ThreadFeed.render-isolation.test.tsx threadFeedNativeRowMapper.test.ts`.

NOT RUN: Release Hermes iOS simulator captures are assigned to the coordinator.

## Audit notes

The first A review found no blockers. Keep the real header and footer in the
render tests, including the action that opens a reader from a native-backed row.
Test changes to the visible reply and failed run lookups. For archive HTML, use
native highlighted rows for Android Source so it needs no WebView.
The existing Korean catalog translates the generic Preview as audio preview,
Source as path and Read as a message status. Use context-specific catalog keys.
