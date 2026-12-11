# Web flat guards and the theme import flake (#5247 follow-ups, ci:full 48748780221)

## Goal

`ci:full` stops failing on `themeImportCss.browser.test.tsx`, and the three #5247 P2 follow-ups from
[2026-12-11-wave18-regression-audit](./2026-12-11-wave18-regression-audit.md) are guarded: Base UI portal parts only
through their shims, no silently dropped Tailwind class in a new web file, and the `v1-seam-pkg-v1-imports` ceiling at
its measured count.

## Baseline & Audit Evidence

Baseline `origin/goat2` 4a069f08b8 (2026-12-11).

- Observed (CI logs, `gh run view --log-failed`): the same symptom in three `ci:full` runs, always in a test that
  holds the host's `update_appearance` answer: 48695709008 and 48748780221 ("keeps a change made while the host checks
  a theme's CSS") and 48683835203 ("never brings back a theme removed while the host checks its CSS"), each
  `expected [] to deeply equal [ '<theme id>' ]` on the provisional theme. #5207 and #5220 raised those waits from the
  1 s default to 10 s; 48748780221 still failed after the full 10 s. The failure screenshots (artifact
  `web-browser-failure-screenshots`) show the importer open, no error, no status and no imported theme.
- Observed: no local reproduction on the baseline: 10 runs of the file with 12 of 16 cores busy, then 32 runs in 4
  parallel loops beside the full browser project, plus 3 full browser-project runs (`VITEST_MAX_WORKERS=6`).
- Inferred from reading code: in the hold tests the host still stores `[]` while it checks the CSS, so applying any host
  read during that window removes the provisional theme, while in the other tests the host already stored it. Pushes
  and `refreshFromHost` answers are held while `pendingSaves > 0`; `syncFromHost`
  (`apps/web/src/appearanceHostSync.ts`, the read on connect, reconnect or a re-advertised `appearanceSync`) applied
  its answer through `reconcileInitialHostRead` with only the mutation-sequence guard, so an answer to a read sent after
  the theme joined the list removed it with no error, and the held save never brought it back.
- Observed: `pnpm check:ratchets` reported `v1-seam-pkg-v1-imports 79 / 201`.
- Observed (Tailwind 4.3.3, `postcss.config.js` built twice): 31 selectors exist only when the files outside
  `apps/web/v1-lift-manifest.json` are scanned; 20 of them are classes that 9 shipped GOAT 2 files write in strings and
  that never reach the build (`agents/`, `media-gen/`, `threads/ContextUsageRing.tsx`,
  `threads/thread-mode/useMainComposerBridge.tsx`); the rest came from test files or code text.

## Decisions

- `syncFromHost` follows the rule the pushes already follow: an answer that lands while this window's own
  `update_appearance` is pending is not applied; the window reads the host again once its writes settle.
- `expectProvisionalTheme` also asserts the host was asked to save the theme, so a future failure says whether the
  import stalled before the theme joined the list or the window dropped it afterwards.
- The portal guard lives in `apps/web/scripts/check-web-flat.mjs` (rule 4 of the retired `check-v1-graph.mjs`, adapted
  to `apps/web/src/popup/base-ui/`), pinned to `@base-ui/react` 1.9.0 in the lockfile and to the installed parts.
- The Tailwind check runs the real `postcss.config.js` twice in child processes (the PostCSS plugin keeps one result per
  stylesheet per process) and counts a class only when a file writes it in a string literal. Today's drops are listed in
  `KNOWN_UNSCANNED_TAILWIND`; the check fails on a new drop and on an entry that is no longer needed. The listed files
  belong to other lanes, so this change records them instead of moving them into the manifest unchecked.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-theme-import-flake-and-web-flat-guards` | web CI reliability lane | `apps/web/src/appearanceHostSync.ts`, `apps/web/src/themeImportCss.browser.test.tsx`, `apps/web/scripts/check-web-flat*.mjs`, `scripts/ratchets.json`, this entry | see PR (2026-12-11) |

## Verification Proofs

- RED on a1b81fa65e^ (baseline code, new test): "keeps a theme whose CSS the host is checking when the window reads the
  host again meanwhile" fails with `expected [] to deeply equal [ 'custom-harbor-night' ]`, the CI message; GREEN after
  the fix (12/12).
- RED: the new `check-web-flat.test.mjs` against the baseline script fails (`does not provide an export named
  'BASE_UI_PORTAL_PARTS'`); a probe file importing `@base-ui/react/dialog` and writing `max-w-[123px]` fails the check
  with both problems; GREEN once removed.
- `node --test apps/web/scripts/check-web-flat.test.mjs`: 10 pass; without `@tailwindcss/postcss` 9 pass, 1 skipped, and
  the check prints `NOT RUN: Tailwind @source coverage`.
- `pnpm check:ratchets`: `v1-seam-pkg-v1-imports 79 / 79`, exit 0.
- On the merged head (origin/goat2 51e344a81a merged in): `themeImportCss.browser.test.tsx` 20/20 runs with 8 of 16 cores
  busy; `pnpm -r typecheck` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Review (Codex gpt-6.1-terra, high, read-only) of 1dee3444e5: 0 P0 / 0 P1. Two P2s fixed in 66cb63e881: the portal
  guard skipped any line starting with `*` (a multi-line import continued by `* as X from "@base-ui/react"` got through;
  comments are now blanked by a scanner that keeps line numbers), and the Tailwind check took a selector's longest class,
  which can be an ancestor (it now takes the last class outside parentheses). Both covered in `check-web-flat.test.mjs`.
- NOT RUN: the check script on Windows; a local reproduction of what triggered the re-read during the held save in CI.

## Open Gaps

- Resolved in [2026-12-11-tailwind-source-coverage-zero](./2026-12-11-tailwind-source-coverage-zero.md): the 9 files in
  `KNOWN_UNSCANNED_TAILWIND` render inside `[data-v1]`, are in the manifest's seam list, and the list is empty.
- P2: Repo Hygiene runs the check without `node_modules`, so the Tailwind part runs only locally, in lane-merge and in the
  release gate. Running `node apps/web/scripts/check-web-flat.mjs` in a CI job that installs dependencies (Fast
  TypeScript checks) would enforce it on every PR; that is a `.github/workflows/ci.yml` change outside this lane.
- P3: "refuses a file whose CSS the strict sanitizer refuses" failed once on a locale race (48430205157, English text
  after switching to Korean); not reproduced, not addressed here.
- The CI trigger of the `syncFromHost` read during the held save was not reproduced locally; if the flake comes back,
  the new assertion in `expectProvisionalTheme` names which half failed.
