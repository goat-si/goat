# 2026-12-14 Web CI unblocker A (ci:full 49125503422)

Base: `goat2` @ `ee3d6f25e56d0a0e408ecd6c4c62235187f77718`. Branch `goat2_freeze-web-ci-unblock-a`.

## Failures and root causes

| Job | Failure | Root cause | Fix |
|---|---|---|---|
| Web browser (31 files) | `Failed to fetch dynamically imported module .vite/deps/...`, `useMemoCache` of null, timeouts | #5938 added `apps/web/src/office/slide-text.ts` (imported only by `presentation.worker.ts`, which Vite's startup scan skips) importing `effect/Function`; Vite found it mid-run, re-optimized and reloaded every open test tab | `effect/Function` added to `optimizeDeps.include` in `apps/web/vitest.config.ts` |
| Web browser | `GitHeader.browser.test.tsx` publish tests | #5948 moved `PublishRepositoryDialog` ids to `useId` | test finds the fields by role and label prefix (each label wraps its control) |
| Web & Desktop | `ComposerVoiceModels.test.tsx` progress 50 | #5948 replaced `<progress>` with a `role="progressbar"` div | test asserts `aria-valuenow` "50" |
| Web & Desktop | `appearanceReview.live.test.tsx` countdown 15 vs 9 | the countdown interval starts in a passive effect; under load fake time moved before it existed | test waits for `vi.getTimerCount() === 1` before advancing |
| Web & Desktop | `checkpointRollback.guards.test.tsx` 12 vs 0 buttons | `useCheckpointPending` hides controls for 300 ms of real time; the CI render took longer | test waits for the card, then drives the window with fake timers (as the sibling slow-failure test does) |

## Verification (lidge, Linux)

- Cold `.vite` cache, `pnpm --filter @goat2/web test:browser` at the first fix commit: 206/207 files passed with no "dependency optimized" or reload line; the one failure was GitHeader, fixed next and then 3/3.
- The three unit files (unit + unit-compiled): 30/30. Under load (a busy loop on each of 16 cores), appearanceReview.live + checkpointRollback.guards passed 20/20 runs.
- `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm --filter @goat2/web build` + `check-entry-bundle.mjs`, `check-discipline.ts origin/goat2 HEAD` (0 findings): all exit 0.
- Dual C-Gate: codex anthropic/claude-opus-5-5 PASS, antigravity gemini-4-neon PASS (no P0-P2). Note below P2: `apps/web/vite.config.ts` dev server may re-optimize once for `effect/Function` when a presentation worker first loads; CI is unaffected.
- NOT RUN: the full browser suite again after the GitHeader test change (only that file was rerun).
