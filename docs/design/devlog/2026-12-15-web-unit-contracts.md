# Web unit failures before 20261215.1

On clean `origin/goat2` at `b64506f7a36dc3e5165dfe8b71dc933d422a1bf6`,
`pnpm --filter @goat2/web test seamContracts.test.ts LiveVisualFrame.p1.test.tsx timelineWorkEntryRowAdaptation.test.ts`
failed three of eight tests twice. The test changes are in `8deacc2f150e3986d984bcf31ff587c508615e40`.

## Findings

- `7b374dbc37` (#6064) added `SetSearchToken` beside configure and disconnect in
  `crates/goat2-host-ws/src/ws/phone_policy.rs:816`. The Web seam now requires all three
  operations in the local-only block. Mutating each operation or the policy broke the match.
- `f228f8aa9b` (#6039) deferred the fullscreen dialog in
  `apps/web/src/components/chat/LiveVisualFrame.tsx:77`. The click mounts an overlay whose effect
  starts loading the chunk. Waiting for the real import in a second React act let the sandbox,
  runtime, focus, follow-up and repair checks pass. Removing that wait reproduced the missing iframe.
- `ad8c76bf4a` (#6056) wrapped the failure message in `CardPreview`. Reversing the import and
  the wrapper restored the exact parent file. Hashing the original
  `apps/web/src/components/chat/TimelineWorkEntryRow.tsx` at `916b5ccc1b2` confirmed the existing
  SHA-256 pin. Each adaptation must still occur exactly once.

## Local verification

The original three files passed 8/8. The wider Web run passed 80/80 across 14 files,
and five separate fullscreen runs passed both tests each time. Passed `pnpm -r typecheck`,
`pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm --filter @goat2/web build`,
`node apps/web/scripts/check-entry-bundle.mjs`, discipline and diff checks.
The evidence rules passed 11/11 and exclude the test and Markdown paths.

NOT RUN: Chromium captures and release CI. No production files changed. Release CI belongs to the release coordinator.
