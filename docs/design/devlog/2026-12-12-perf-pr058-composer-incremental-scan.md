# Composer incremental scans and mention persistence

Base: `22663447dd4e5ea434462a9b17443ae9b1d8a458`.

Long-run decorations previously scanned every text node on every document change. The plugin now maps its previous decorations, rescans affected textblocks and falls back to a full scan for steps without mapped ranges. Composition keeps its map-only behavior. Mention picks update memory immediately and coalesce writes; flushing merges a fresh storage snapshot, including on page hide and when the document becomes hidden.

RED: `pnpm --filter @goat2/web exec vitest run --project unit src/composer/composerEditorPerf.test.ts src/composer/mentionUsageStore.test.ts` produced 3 failures: 200 text nodes visited instead of 1, five synchronous writes instead of zero, and a synchronous pagehide test write.

Initial GREEN: the same command reported 2 test files passed, 11 tests passed; the work-count assertion reported 1 visited node. Further validation on the final changes is recorded in the delivery report.

NOT RUN: visual client verification; no UI appearance changes were made.
NOT RUN: `pnpm check:i18n`; no UI strings changed.

Final focused check: `pnpm --filter @goat2/web exec vitest run --project unit src/composer/composerEditorPerf.test.ts src/composer/mentionUsageStore.test.ts src/composerCatalogFeeds.test.ts` — 3 files passed, 24 tests passed. `node scripts/check-discipline.ts` — 0 findings. The full web test run was interrupted after reporting failures in memory settings and existing composer catalog tests; the latter were subsequently updated for deferred writes and pass in the focused run.
