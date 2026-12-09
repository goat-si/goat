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

Filled in on the final head below.
