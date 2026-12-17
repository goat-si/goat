# Mobile Pen attachment previews and WAV conversion

## Findings at 3f3cfe234d

- Inferred from the call chain at `apps/mobile/src/lib/attachmentDocument.ts:137-151` and
  `packages/goat2-client/src/shared/workspaceFileRead.ts:202-203`. A buffered Pen GET can carry valid
  bytes without a stream. The preview reader rejected it before decoding. The thread file tree uses
  a separate project read path.
- `packages/contracts/src/voiceWav.ts:116-124` passed up to 32,768 arguments per conversion call,
  as did GOAT 1 at `916b5ccc1b2` in the same file. The limit is engine-dependent.

## Changes and observations

- Red at `f4e34a0b93` against that base. The focused test filters below produced 3 client failures
  and 5 Pen GET failures with unavailable streams, plus 1 WAV RangeError under a simulated
  4,096-argument limit.
- `edd82fa916` keeps GET construction unchanged. The reader prefers streams and uses the buffered
  bytes only without a reader, checking cancellation again after the read. The byte view passed to
  the decoder stops after 1 MiB plus one truncation byte. This does not limit the original buffered
  transfer. The WAV encoder passes at most 1,024 arguments at once and keeps one Base64 encoding pass.
- Observed with Node and the installed whatwg-fetch 3.6.20 using Node Blob and a FileReader adapter.
  UTF-8 text, an empty body and 206 bytes all produced the expected previews.

## Verification on the implementation

- `pnpm --filter @goat2/client test workspaceFileRead filePreview delimitedPreview --maxWorkers=2` passed 113.
- `pnpm --filter @goat2/contracts test voiceWav --maxWorkers=2` passed 2.
- `pnpm --filter @goat/mobile test penHttpTunnel environmentWavTranscriber mobileSpeechRequest attachmentDocumentPresentation localAttachmentPreview voiceTranscription --maxWorkers=3` passed 113.
- `pnpm --filter @goat2/client-runtime test remoteTranscription --maxWorkers=2` passed 27.
- Contracts, client and mobile typechecks, changed-file oxlint, ratchets without ceiling edits,
  `node scripts/check-discipline.ts 3f3cfe234d HEAD` and `git diff --check 3f3cfe234d HEAD` passed.
- NOT RUN: simulator or physical-device QA, full suites and hosted CI. The mobile tree changes tests only.
