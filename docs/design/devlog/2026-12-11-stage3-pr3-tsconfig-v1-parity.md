# Stage 3 PR-3 (V3a): tsconfig.v1.json takes tsconfig.json's compiler options (2026-12-11)

Branch `goat2_stage3-pr3-tsconfig-v1-parity`, base `origin/goat2_stage3-pr1-graduate-v1-lift` `2528796d46` (Stage 3 PR-1
#5218, still open when this branch was cut); rebased onto `origin/goat2` `c216b865b0` after #5218 landed as `17c39ee606`. Runs beside Stage 3 PR-2 (orphan pruning), which owns `packages/v1`.

## Goal and limits

`apps/web/tsconfig.v1.json` checks the lifted v1 tree with the same compiler options as `apps/web/tsconfig.json`, so the
flatten (PR-6) can drop `exclude: ["src/v1"]` from `tsconfig.json` without an options fight. Zero behavior change: no
file deleted, no `packages/v1` file, export or allowlist touched, every edit inside `apps/web/`.

## Audit (observed at `2528796d46`)

Option delta, `tsconfig.v1.json` against `tsconfig.json` (both extend `tsconfig.base.json`):

| option | tsconfig.v1.json before | tsconfig.json / after |
|---|---|---|
| `module` | `Preserve` | `ESNext` |
| `verbatimModuleSyntax` | `false` | `true` (inherited from the base) |
| `erasableSyntaxOnly` | `false` | `true` (inherited from the base) |
| `lib` | `ES2023`, `ES2024.Promise`, `ESNext.Disposable`, DOM | `ESNext`, `DOM`, `DOM.Iterable` (a superset) |
| `types` | `vite/client`, `node` | `vite/client` |

`jsx` and `moduleResolution` already matched; `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes` and
`useDefineForClassFields` come from the base in both. The independent review checked the parsed options with the
TypeScript API: they now match except `paths` (v1's alias map in `tsconfig.v1.paths.json`), which PR-6 has to carry
into `tsconfig.json`.

Switching the options produced 78 new errors over the whole tree (`typecheck:v1-all`), 22 of them in the gated
reachable set, all under `apps/web/src/v1`:

- TS1294 (`erasableSyntaxOnly`), 70: constructor parameter properties in 29 files (15 production, 14 test). No enums,
  no namespaces.
- TS1484 (`verbatimModuleSyntax`), 8: type imported as a value in 7 files.
- Node types: none. `@types/node` still loads through dependencies (66 files in the program), so dropping `"node"`
  aligns the configs without hiding Node globals. The two non-test Node-global uses in `src/v1` were fixed anyway:
  `hooks/useCopyToClipboard.ts` (`NodeJS.Timeout`) and `seam/goat2/i18n.tsx` (`typeof process`).

## Changes

- `apps/web/tsconfig.v1.json`: the options above; comments in it, `tsconfig.json` and `tsconfig.v1-all.json` updated.
- Parameter properties: an AST codemod (TypeScript compiler API) turned each one into a field declaration with the
  same modifiers (`private`, `readonly`, `override`, `public`) placed first in the class body, and a
  `this.x = x` right after `super(...)` or at the start of the constructor. Vite 8's oxc transform already emits
  parameter properties this way with `useDefineForClassFields` (fields first, assignments after `super`), checked with
  `transformWithOxc` on both forms, so instance field initializers see the same values as before.
- Type-only imports: TypeScript's `convertToTypeOnlyImport` fix through `getCombinedCodeFix` on a language service
  over `tsconfig.v1-all.json`; two merged imports got their missing space back by hand.
- `useCopyToClipboard.ts`: `ReturnType<typeof setTimeout>`. `i18n.tsx`: a module-local
  `declare const process: { readonly versions?: { readonly node?: string } } | undefined` keeps the Vitest detection
  byte for byte and needs no Node types; the declaration is erased.

## Verification (observed on this branch, Linux lane machine)

- Build: `vite build` through Vite's API with the repo config plus a probe plugin listing every chunk's module ids,
  output in the lane scratch folder. Two baseline builds were identical (deterministic). After the edits: 6869 module
  ids and 968 output files, module id list and every file's SHA-256 identical to the baseline. No minifier diff.
  Repeated after the rebase: `origin/goat2` `c216b865b0` against this branch's head, 6872 module ids and 968 files,
  again identical.
- `node apps/web/scripts/tsc-v1.mjs tsconfig.v1.json`: exit 0 before and after.
- `pnpm --filter @goat2/web run typecheck:v1-all`: 1154 errors before the change, 1232 with the new options and no
  fixes, 1154 after (after the rebase: 1155 on `origin/goat2` and 1155 on this head, the one extra error came with
  #5217); the 11 lines that differ from the baseline are the same errors moved by a few lines in edited
  test files. The tree-wide check is not a gate (its own comment) and still carries those 1154 errors, which PR-6 has to
  clear or scope before the `exclude` can go.
- `node apps/web/scripts/check-v1-graph.mjs`: 0 problems. `pnpm check:ratchets`: pass, no ceiling raised.
  `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 problems (all rerun on the rebased head). `node scripts/check-discipline.ts 2528796d46`: 0 findings; `git diff --check` clean.
- `pnpm -r typecheck`: exit 0, 16 packages done (before and after the rebase).
- `apps/web` unit tests (`pnpm test`: unit + unit-compiled): 1047 files, 7328 passed, 1 skipped, 2 failed.
  - `seam/goat2/timeline/rowsFilter.test.ts` pins the SHA-256 of the lifted `components/chat/MessagesTimeline.tsx` with
    its recorded adaptations cut out; the type-only `ExpandedImagePreview` import is now one of them (the v1 hash is
    unchanged). Rerun: 4 of 4 pass.
  - `seam/goat2/sidebar/threadMenu.test.ts` ("offers v1's thread actions in v1's order") expects no `clear-session`
    item, which #5215 (`f1fd78a2ce`) added. It fails the same way with `apps/web/src/v1` checked out at the base
    `2528796d46` and is unchanged on `origin/goat2` `c216b865b0` (fails there too): pre-existing, outside this PR.
  - After the rebase (head `3f2688534b`, run beside `pnpm -r typecheck`): 1049 files, 7336 passed, 1 skipped, 3 failed:
    `threadMenu` above and two in `src/threads/BotCodingFold.test.tsx` (GOAT 2 code this branch does not touch). That
    file alone passes 9 of 9 on this head and on `origin/goat2`: a timing failure under load, not this change.
- Independent review: Codex `gpt-6.1-terra`, reasoning high, read-only, round 1: 0 P0/P1/P2/P3, verdict PASS.

NOT RUN: browser-project Vitest files (`*.browser.test.tsx`, Playwright runner): 7 of the edited test files belong to it
and change only in test-double class syntax; the CI web browser job covers them.
