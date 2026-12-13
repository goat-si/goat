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

## Red tests

At `e1f2520c3b61b239b2d8dde055f72685c670caa3` the same four-file command
exited 1 with 9 failed and 23 passed. Markdown and MDX had no preview, a
partial document had no mode tabs, two attachments lacked tabs, two ZIP
entries showed raw source and neither feed offered Read. The rendered tests
use the actual header and action mapping. The native view double applies
batches with the module's reference reducer. Mobile typecheck passed.
The coordinator authorized the TS footer wiring subject to a clean merge
simulation against #5988 at `4cf4c2637212b712666f0bd21b5f79699e23c8aa`.

The second A reviewer blocked two unspecified connections. ZIP now needs
separate presentation and storage decisions. Keep HTML as in-memory text,
pass the original kind to presentation and render its visible text in a
native scroll view. The native-backed footer needs the existing failed-run
set and combined visible copy map, with both included in the memo inputs.
Also preserve source line navigation when switching modes. The tests exercise
both render paths and the generic action event.

## Implementation

Grok passed the amended plan. Workspace Markdown and HTML, attachment and
archive switches reuse the existing mode state and themed segmented control.
Line requests start in Source. ZIP HTML gets a text-only view with block
breaks and entity decoding. The retained Source shows the original decoded
bytes. Captured Markdown without an environment uses the selectable Markdown
renderer with file typography.

The full-screen reader mounts the native Markdown renderer on tap. Only the terminal,
settled footer can offer Read, with completed projected status, no failed run
and at least 800 UTF-16 units in the visible answer. The existing Copy map
supplies combined segments. The adapter checks the current settled rows on
tap. No native module change, new subscriptions or streaming parser work.

The RN harness initially kept the real settling guard active. Advancing the
test clock by STREAM_SETTLING_GUARD_MS and requiring Copy before Read isolated
the failure. Restoring just the three old thread runtime files from the base
with that stronger test reproduced both missing buttons (2 failed, 2 passed).
With the change all four render tests passed. Targeted file, stream isolation,
mapper, compiler and locale tests passed (8 files, 2,061 tests).

## Independent checks and follow-up

Both C reviewers passed `3c7f637ef89abfaf5f7bb20830408d86cf53dce8`
with no blockers. Astra identified two P2 cases. A ZIP document with an
omitted closing head tag returned “No preview for this file” instead of
its body. The new regression failed before the fix and passed afterwards.
The direct streaming-to-completed test also confirms that Read follows
each platform's existing Copy footer timing. RN has a settling guard,
the native-backed footer appears on completion. Neither loads the reader
until a tap. No timing change or new timer was added to the runtime.

On `d94f83a3f3bf903fcb7ce4f39498afb50ba40e43`:

- `pnpm --filter @goat/mobile test --maxWorkers=2 ZipArchiveView.test.tsx ThreadFeed.render-isolation.test.tsx` passed 13 tests. Mobile typecheck passed.
- `pnpm --filter @goat/mobile test --maxWorkers=6` ran 1,097 files.
  10,205 tests passed, one skipped and two failed. The full run was red.
- `pnpm --filter @goat/mobile test --maxWorkers=2 freezeGuard.test.ts withAndroidReleasePerf.test.mjs`
  ran on identical working files to the pinned baseline and again after
  restoring the implementation (verified clean). Both runs passed 12 and
  failed one. Expo image decoding failed only in the full run. The Android
  release plugin passed both isolated runs. The failure at
  `apps/mobile/src/freezeGuard.test.ts:282` reproduced on both revisions
  for six GoatLiveAudioModule entries (capture, speak and stop on iOS and
  Android). The voice lane owns that code and its review inventory.
- `git merge-tree --write-tree HEAD 4cf4c2637212b712666f0bd21b5f79699e23c8aa`
  returned a clean tree, `88cb2d338ac1da47eecf834518b8533b736cd5ad`.
  No files in the native feed module changed.

NOT RUN: Device frame-rate profiling. The tests verify mount timing and
row isolation. The coordinator owns paired Release Hermes screenshots.

## Dependency check

At `f721f037b7`, `pnpm check:ratchets` rejected the direct reader import of
FileMarkdownPreview (one new cross-feature import and an eighth edge in the
threads-to-files cycle). The reader now loads the same SelectableMarkdownText
renderer inside its own scroll view, with assistant typography and the existing
environment-aware web link handler. This keeps assistant text out of file
frontmatter masking and removes the new cross-feature dependency. No allowlist
change. Updated the renderer spy at that boundary. The two feed suites and
`codeBlockMarkdown.test.ts` passed 24 tests and mobile typecheck passed.

## 2026-12-14 · iOS header clearance after simulator review

The coordinator reported that on `ab95164fe6317d099a2b32e594478266d691919e`
Release Hermes rendered the file and long reply correctly but placed the
workspace file switch under the status bar. Under `apps/mobile/src`,
`features/files/ThreadFilesHeaders.tsx:88,137–145` already requested an
opaque header. The native header is outside the screen layout in
`native/createV5StackNavigator.ios.tsx:255–272`. The column provides the
measured overlap through `native/NativeColumnContent.ios.tsx:32`.
GOAT 1 `bd37d35b33`, `features/files/ThreadFilesRouteScreen.tsx:134,208,231`,
reserves the top once for the partial-file notice and has no segmented switch.

The workspace switch now reserves that overlap in flow on iOS only. A
measured zero is valid. Before measurement the fallback is the safe top
plus the existing iOS navigation bar metric. The partial notice and source
surface already request zero behind the switch at
`features/files/ThreadFilesRouteScreen.tsx:150,243`.

- Red `a8bee3509f323a95fd64a0488bfa1c0267ba4853` ran the four file suites
  via `pnpm --filter @goat/mobile test --maxWorkers=4 ThreadFileScreen.folder.test.tsx FileSourceSurface.test.tsx SourceFileSurface.test.tsx ZipArchiveView.test.tsx`.
  Two failed and 21 passed. Both full and partial files reserved 0 for a
  simulated 118-point header.
- Green with `ThreadFilesHeaders.android.test.tsx` added to that command
  passed 24/24 and mobile typecheck passed. The route tests check both
  modes, a changed height, measured zero and an absent measurement. The
  Android assertion runs separately because the release transform inlines
  iOS in the route suite. These are layout-input assertions in a rendered
  component harness.
- NOT RUN: Release Hermes image recheck in this lane. The coordinator
  rechecks the pushed head on the paired simulator.
