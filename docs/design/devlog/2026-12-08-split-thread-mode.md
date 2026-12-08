# Split ThreadMode.tsx into thread-mode modules

## Goal
`apps/web/src/threads/ThreadMode.tsx` (2,169 lines) becomes a public entry point under 1,000 lines with its internals in
`apps/web/src/threads/thread-mode/`, with no behavior, export, visual, keyboard or focus change.

## Baseline & Audit Evidence
- Baseline `origin/goat2` c31eb00a89 (2026-12-08). Observed: `ThreadMode.tsx` 2,169 lines; `ThreadColumn` alone ~1,080 lines.
- Observed on the baseline: `pnpm --filter @goat2/web typecheck` exit 0; `vitest run --project unit src/threads` 46 files, 274 passed, 1 skipped.
- Source-text guards that read `ThreadMode.tsx`: `ui-state/shellPolish.test.tsx` (`data-thread-main`), `planned/registry.test.ts`,
  `threads/darkModeSurfaces.test.ts`, `threads/sidebarSyncStatus.test.tsx`, and the i18n hard-coded baseline entry "Working for {}".

## Decisions
- `ThreadMode`, `WorkFold` and `queryMainComposerInput` stay in `ThreadMode.tsx`, so the sidebar sync status guard and the
  i18n baseline key need no change; every former export is re-exported from `ThreadMode.tsx`.
- Moves were made by line range with a script (no hand transcription). `ThreadColumn`'s contiguous blocks moved verbatim
  into custom hooks called where the block was: `useLocalCheckoutBranch`, `useThreadModelSelection`, `useThreadModes`,
  `useThreadComputerUse`, `useThreadRunControls`, `useMainComposerBridge`; two pure helpers in `threadColumnHelpers.ts`.
  Effects keep their relative order; only some `useState` calls changed position.
- `thread-mode/*` never imports `../ThreadMode.tsx` (no cycle).
- The moved `eslint-disable-next-line react-hooks/exhaustive-deps` got a reason (discipline `suppression-reason` on added lines).
- `scripts/ratchets.json` `file-lines-over-1000` lowered 15 -> 14 (only this ratchet).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ts_r6_split_thread_mode` | TS refactor lane r6 | this split | see final report (2026-12-08); not landed (release freeze) |

## Verification Proofs
On 48a9f8fa02 (observed):
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `vitest run --project unit` (whole web unit project) -> 810 files, 5,546 passed, 1 skipped.
- `vitest run --project browser` on the 27 `*.browser.test.tsx` files importing `ThreadMode.tsx` -> 221 passed.
- `pnpm run check:ratchets` -> pass; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Line counts: `ThreadMode.tsx` 741, `thread-mode/ThreadColumn.tsx` 739, every other new file 14-122.

NOT RUN: Rust builds and tests (TS-only lane), the full browser project, Playwright e2e, the packaged app.

## Open Gaps
- None from review: Codex gpt-6.1-terra xhigh independent review of 48a9f8fa02 returned PASS with no P0/P1/P2/P3 findings (exports, importers, cycles, effect order, test guards and the ratchet checked; it reran check:ratchets, exit 0).
- PR is held until the coordinator lifts the release freeze.
