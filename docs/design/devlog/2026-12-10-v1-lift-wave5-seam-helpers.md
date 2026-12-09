# v1-lift wave 5: model short names, path link targets and theme CSS refusals off packages/v1 (2026-12-10)

Part 3 `v1-lift`, after #4990 (search ranking, video MIME). Base `origin/goat2` @ `f521c5a696`. #4992 (voice WAV,
terminal labels, agent durations) is open; none of its code files are touched here, and both PRs add to
`docs/PROVENANCE.md` (this one only at the bottom; `git merge-tree` against #4992's head is clean).

## What

Seven GOAT 2 seam files stop importing three packages/v1 modules and import seam-local pure copies:

| Seam consumers | New local module | GOAT 1 source @ `916b5ccc1b2` |
|---|---|---|
| `composer/composerUnifiedMentions.ts`, `composer/useComposerTriggerSources.ts` | `composer/modelShortName.ts` | `packages/client-runtime/src/modelShortName.ts` (`resolveModelShortName`) |
| `rightPanel/V1ThreadRightPanel.tsx`, `forge/V1GitActionControlsParts.tsx`, `files/FileMarkdownWysiwyg.tsx` | `pathLinkTarget.ts` | `packages/shared/src/fileLinks.ts` (`resolvePathLinkTarget`), `packages/shared/src/path.ts` (four path checks) |
| `themeCss.ts`, `themeFileImport.ts` | `themeCssErrors.ts` | `packages/shared/src/themeCssErrors.ts` (`isThemeCssResourceError`) |

All paths are under `apps/web/src/v1/seam/goat2/`. The four v1 files are byte-identical to GOAT 1 at `916b5ccc1b2`
(checked with `cmp`). The copied line ranges are unchanged apart from dropped `export` keywords on helpers the seam
does not call; `stripModelQualifier`, `parseFileUrlHref` and the file link label helpers are left out. Non-test
seam files now import 75 distinct v1 shared/client-runtime modules, down from 78 (each module counted once whether
reached through `@goat/...` or a relative `packages/v1` path); the three removed are exactly these.

## Why these domains

The audit covered every `@goat/shared`, `@goat/client-runtime` and relative `packages/v1` import in non-test
seam files. It left out the digest-pinned `split:` folders (`timeline/messages-timeline/`,
`palette/command-palette/`), Schema-backed modules (`preview`, `threadLinks`), wire formats (composer context
records, `composerTrigger`, `markdownLinks`), modules shared with many lifted files (`keybindings`,
`themePalettes`), the larger usage modules, and the files of #4992. These three are pure functions with no I/O,
settings or Schema, have no packages/v1 imports left after the copy, and none of the seven consumers is pinned in
`scripts/v1-lift.d`. `pullRequestAnchor` was a candidate but needs `@noble/hashes`.

## Audit

A-Gate and C-Gate (Codex gpt-6.1-terra, xhigh) on `e732d94b5a`: pass, no P0/P1/P2. A-Gate compared every copied body
with the v1 source and GOAT 1 blobs and found no issue. C-Gate's two P3s are fixed: the PROVENANCE range for
`fileLinks.ts` now ends at line 105, where `resolvePathLinkTarget` ends, and this entry says how it relates to #4992.
C-Gate could not reproduce the module count, so it is now defined above.

## Verification

At code head `76e33dfc70`, on macOS:

- New tests (`composer/modelShortName.test.ts`, `pathLinkTarget.test.ts`, `themeCssErrors.test.ts`): 74 passed. They
  port GOAT 1's cases, pin exact output for position suffixes (range ends, zero lines and columns, `#L` text), home
  folders on macOS, Linux and Windows, UNC and drive cwds, and real sanitizer refusals. Parity sweeps compare each copy
  with the v1 module over 7,260 model inputs, 2,600 path inputs and 15 error values. Mutation checks (a variant word,
  the Linux home pattern, the `./` strip, the `instanceof Error` guard) each failed the tests.
- Vitest unit and unit-compiled over the consumer folders and every other suite that imports a changed consumer:
  156 files, 1,164 tests passed. Browser project: `themeCss`, `FileMarkdownWysiwyg`, `V1FilesSurface`,
  `V1ThreadRightPanel` (4 files, 42 tests) passed.
- `pnpm -r typecheck`, `pnpm check:i18n` (0 problems), `pnpm check:ratchets` (react-compiler-bailouts 0 / 0): exit 0.
- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: the other browser suites that reach these consumers, full web Vitest suite, Playwright/e2e, cross-platform
full CI (pure helper move; fast CI covers the PR).
