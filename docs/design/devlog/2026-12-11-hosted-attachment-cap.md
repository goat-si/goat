# Hosted attachment cap

Baseline: `98e812109617c6062d5fc239b0f620223381e074`. The hosted upload used the Pen fetcher's 8 MiB buffered JSON cap; the existing asset fetcher has a separate 50 MiB cap, matching the file upload contract. Route uploads through that fetcher; the host retains its own upload checks and ordinary HTTP keeps its default cap.

Observed: `pnpm --filter @goat2/web exec vitest run src/v1/seam/state/attachmentUploadQueue.test.ts` failed before the fix with `Upload failed` for a 9 MiB upload through the real Pen fetcher. After the fix all 8 tests passed, including the ordinary HTTP cap assertion.

NOT RUN: live hosted end-to-end upload; the regression uses a bounded fake Pen stream.
