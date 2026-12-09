# v1-lift wave 3: search ranking and video MIME detection off packages/v1 (2026-12-10)

Part 3 `v1-lift`, after #4965 (usage number formatting) and #4978 (changed-file kinds). Base `origin/goat2` @
`d94187eb1d`.

## Audit of the remaining seam imports

Observed with `git grep` over `apps/web/src/v1/seam/goat2/` at the base: non-test seam files import 41 distinct
packages/v1 modules (46 with tests), through `@goat/shared/*` or relative `packages/v1/*` paths; after this change 39
(the two parity tests add `@goat/shared/image` on purpose). The largest groups are `keybindings` (12 imports),
`themePalettes` (7), `contracts/src/server.ts` (5, mostly types), `inlineSkills` (4) and
`goatMcpToolPresentation` (4). Most of the rest are single imports of larger modules with their own packages/v1
dependencies (`paletteSearch`, `toolOutput`, `threadLinks`, `usageLimits`, `markdownPipeline`) or composer
context records that are wire formats.

## What

Two pure domains with no packages/v1 dependencies left after the copy:

- Search ranking. `palette/browse.ts` (`@goat/shared/searchRanking`) and `composer/composerTriggerSearch.ts` (a
  relative `packages/v1/shared/src/searchRanking.ts` path) now import `apps/web/src/v1/seam/goat2/searchRanking.ts`.
  It holds GOAT 1's `normalizeSearchQuery` and `scoreQueryMatch` with their private helpers, function bodies
  unchanged; `scoreSubsequenceMatch` is no longer exported and the ranked-insert helpers are left out because the
  seam does not call them.
- Video MIME detection. `composer/ComposerPromptEditor.tsx`, `composer/ComposerAttachmentStrip.tsx` and
  `useComposerAttachmentUploads.ts` now import `apps/web/src/v1/seam/goat2/composer/videoMime.ts`: GOAT 1's
  `videoMimeType` unchanged, with a private copy of the generic MIME set from `image.ts` (same five entries).

Lifted v1 files keep the v1 modules through `apps/web/src/v1/aliases.json`; none of the five importers is pinned in
`scripts/v1-lift.d`. No `scripts/v1-lift.d` entry is added for the helpers (same as #4965 and #4978).

## Why these domains

Both modules are pure functions over strings with no settings or I/O, so a copy keeps output identical. Not picked:
keybindings and theme palettes (shared with many lifted files and with Schema-backed settings), `server.ts` (contract
types), and composer context records (wire formats whose parse rules a copy could drift from).

## Tests

`searchRanking.test.ts` (10 tests) ports GOAT 1's cases, asserts the exact score of every tier (exact, prefix,
boundary, includes, fuzzy), the 64 cap, missing bases, `ignorePosition` and empty inputs, and sweeps 10 tier sets x
16 values x 12 queries against the GOAT 1 module. `videoMime.test.ts` (9 tests) ports GOAT 1's cases, covers every
extension, case, parameters, dot handling and non-video types, and sweeps 19 names x 18 MIME types (including every
entry of GOAT 1's `GENERIC_MIME_TYPES`) against the GOAT 1 module. A mutation check (length cap 64 -> 63, one
generic MIME entry removed) made 5 of the 19 tests fail; the copies were restored.

## Verification

Code head `19d2189916` (the final commit only fills this section; every check below was rerun on the final head with
the same results), on macOS:

- Vitest (`apps/web`, unit + unit-compiled) `src/v1/seam/goat2/searchRanking.test.ts`, `composer/videoMime.test.ts`,
  `palette/` and `composer/`: 52 files, 350 tests passed (the two new files: 19 tests). Other suites that reach the
  changed importers: `src/threads/remoteThreadMentionWire.test.tsx`, `src/threads/darkModeSurfaces.test.ts`,
  `seam/components/chat/MessageMediaGrid.test.tsx` 19 tests passed; browser project
  `seam/goat2/composerUploads.browser.test.tsx`, `composer/ComposerIssues.browser.test.tsx` 16 tests passed.
- `pnpm -r typecheck`, `pnpm check:i18n` (0 problems), `pnpm check:ratchets` (react-compiler-bailouts 0/0): exit 0.
  `scripts/ratchets.json` is unchanged.
- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- A-Gate (Codex gpt-6.1-terra, xhigh) on `19d2189916`: PASS, no P0/P1. It confirmed both domains are pure, no
  importer is in the lift manifest, and mixing the local `scoreQueryMatch` with the lifted `providerSkillSearch.ts`
  (still on v1) changes no ranking because the bodies are identical. It noted the omitted ranked-insert helpers and
  `VIDEO_FILE_EXTENSIONS` stay available in the v1 module, which no switched importer uses.
- C-Gate (Codex gpt-6.1-terra, xhigh) on `19d2189916`: PASS, no P0/P1; reran the Vitest set, v1-lift and
  discipline checks with the results above and confirmed the PROVENANCE line ranges.
- Both gates raised one P3: this section was a placeholder. Fixed in the final commit.

NOT RUN: full web Vitest suite, Playwright/e2e, cross-platform full CI (pure helper move; fast CI covers the PR).
