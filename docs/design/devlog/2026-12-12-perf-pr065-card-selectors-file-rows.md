# Card projections and file rows

Base: `68cdd6c8dcb4eff2c066b4f6b7a1bcbcc429cb68`.

`botRows` and `workerThreads` recreated projections on unrelated card publications. Reuse the previous result when every projected field or worker reference matches; retain only weak links to the preceding index. Cache worker indexes separately per node argument and card revision. `sortBotTasks` intentionally returns a new array as its documented standalone sorting helper; primitive predicates and comparators need no reference cache.

RED: `pnpm --filter @goat2/web exec vitest run src/host/cardSelectors.test.ts -t 'preserves projections across unrelated publications'` failed on the unchanged base at the `botRows` identity assertion. GREEN: the selector suite passed after the change (10 tests).

The existing file tree already uses the tree library's windowed renderer and default overscan. A Chromium test with 5,000 entries asserts fewer than 100 mounted tree items and uses End then Control-Space to select the last item. The complete `V1FilesSurface.browser.test.tsx` run passed (23 tests). `pnpm --filter @goat2/web typecheck` exited 0 and `node scripts/check-discipline.ts` reported 0 findings. `pnpm check:ratchets` exited 0, including file-lines-over-1000 0/0 and manual-memo-hooks 25/25. No tree implementation change was made.

Light and Dark screenshots of the file browser (demo host, right panel Files) look the same before and after the
change, as intended: nothing about the panel's rendering changed.

Full `pnpm --filter @goat2/web test` on the reviewed head: 7549 passed, 1 failed. The failure is
`src/host/c52c.test.ts` "serves and unsubscribes live host status", which also fails on `goat2`.

Review (Codex `gpt-6.1-terra`, high), round 1: APPROVE, no P0/P1. Its P2 is fixed: the 5,000-file test now also
checks the mounted row bound after End, once the last file is loaded and drawn (23/23 pass).

NOT RUN: exact mounted row counts beyond the under-100 bound.
