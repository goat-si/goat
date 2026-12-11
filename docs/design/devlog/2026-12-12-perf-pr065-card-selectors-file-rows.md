# Card projections and file rows

Base: `68cdd6c8dcb4eff2c066b4f6b7a1bcbcc429cb68`.

`botRows` and `workerThreads` recreated projections on unrelated card publications. Reuse the previous result when every projected field or worker reference matches; retain only weak links to the preceding index. Cache worker indexes separately per node argument and card revision. `sortBotTasks` intentionally returns a new array as its documented standalone sorting helper; primitive predicates and comparators need no reference cache.

RED: `pnpm --filter @goat2/web exec vitest run src/host/cardSelectors.test.ts -t 'preserves projections across unrelated publications'` failed on the unchanged base at the `botRows` identity assertion. GREEN: the selector suite passed after the change (10 tests).

The existing file tree already uses the tree library's windowed renderer and default overscan. A Chromium test with 5,000 entries asserts fewer than 100 mounted tree items and uses End then Control-Space to select the last item. The complete `V1FilesSurface.browser.test.tsx` run passed (23 tests). `pnpm --filter @goat2/web typecheck` exited 0 and `node scripts/check-discipline.ts` reported 0 findings. `pnpm check:ratchets` exited 0, including file-lines-over-1000 0/0 and manual-memo-hooks 25/25. No tree implementation change was made.

NOT RUN: before/after screenshots and exact mounted row counts.
NOT RUN: complete web suite (both runs interrupted).
