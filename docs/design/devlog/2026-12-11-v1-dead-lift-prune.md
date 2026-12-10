# V1 web dead-lift audit and prune (2026-12-11)

## Goal

Find every file under `apps/web/src/v1/` (outside `seam/`) that no production entry point of the web app reaches,
delete the confirmed-dead lifts with their orphaned tests and lift-list lines, and keep `scripts/v1-lift.py --check`,
typecheck, ratchets, i18n, parity and discipline green. Out of scope (other lanes): `apps/web/src/v1/seam/**`,
`apps/web/src/usage/**`, `apps/web/src/artifacts/**`, `apps/web/src/v1/components/sidebar/**`, `packages/v1/**`,
`scripts/ratchets.json`, Rust.

## Baseline & Audit Evidence

Baseline `origin/goat2` `bba00f340e`. `python3 scripts/v1-lift.py --check`: 1571 lifted, 229 bridges, 0 problems
(observed). `apps/web/src/v1/` holds 1021 files outside `seam/` (56 tests) and 1509 under `seam/`; 714 v1 test files in all.
Two earlier lanes already pruned this tree: W1-8 (`docs/lanes/W1-8.md`, 46 files) and R3-L4
(`2026-12-08-r3-l4-frontend-cleanup.md`).

Method (observed, two independent passes):

1. Import graph over `apps/`, `packages/` and `scripts/` that resolves relative specifiers, `~/`,
   `apps/web/src/v1/aliases.json` + `seam/npm-aliases.json` (importers under `src/v1` and the lifted `packages/v1`
   roots, as `apps/web/vite-plugin-v1.ts` does), `workspace-bridges.json`, the `@v1/*` narrow entries, the plugin's
   hand-coded redirects, workspace package exports, the forge-helper `tsconfig.v1.json` paths, dynamic `import()`,
   `vi.mock`, `new URL(..., import.meta.url)`, `import.meta.glob`, CSS `@import`/`url()` and `index.html` scripts.
   Production roots: `apps/web/index.html`, `apps/web/vite.config.ts`, `apps/web/public/*`, and non-test sources of
   `apps/forge-helper/src`, `apps/mobile/src` and `apps/desktop/src`.
2. A production `vite build` of `apps/web` with a reporting plugin on the main and worker builds: every module id the
   build loaded and its rendered bytes after tree shaking.

Findings, code files outside `seam/` (observed):

| File | Prod graph | Prod build | Decision |
|---|---|---|---|
| `lib/projectScriptTerminal.ts` (+ test) | unreachable | not loaded | delete: GOAT 2 never reuses a drawer terminal (PROVENANCE run row) |
| `components/terminal/closingTerminals.ts` (+ test) | unreachable | not loaded | delete: no importer; only a `tsconfig.v1.json` typecheck entry |
| `components/chat/ThreadContextDragGhost.tsx` | unreachable | not loaded | make it a `bridge:` lift: `vite-plugin-v1.ts` redirected its only import (CommandPalette) to the seam copy |
| `components/settings/{DiagnosticsSettings.logic,cpuTime}.ts` | test only | not loaded | keep: imported by `seam/goat2/developerSettings.test.tsx` (seam, out of scope); PROVENANCE stages them for P6-H |
| `test-fixtures.ts` | test only | not loaded | keep: imported by `seam/goat2/sideChat/sideChatTabs.test.ts` |

The other unreachable files are licence and notice files, `i18n/translations/*.json`, native ABI fixtures,
`workspace-bridges.json` (read by the Vite plugin) and tests. The only v1 test outside `seam/` with no live target was
`projectScriptTerminal.test.ts`. Files the build does not load but the graph reaches through type-only imports
(`threadContextDrop.logic.ts`, `timelineLatestRun.ts`, `CodexSetupSection.types.ts`, `solar/iconNode.ts`,
`sentFromNavigation.ts`) stay: the v1 typecheck needs them.

Found, not changed (left for the owning lanes): 16 non-bridge lifted files are loaded but tree-shaken to 0 bytes,
because a verbatim lifted importer or a seam module imports them for an export nothing renders. Examples:
`components/settings/CustomModelEditor.tsx` (389 lines, via `ProviderModelsSection.tsx`),
`components/ProviderUpdateLaunchNotification.logic.ts` (455), `components/chat/composerProviderState.tsx` (258),
`components/settings/{providerStatus,settingsScope,useCustomModelSaves,ProviderAcpCustomModels,CodexSetupSection.logic}.ts`,
`components/sidebar/{frozenReorder,threadDeletionFallback}.ts`. Removing them means editing a verbatim importer
(an `adapted:` record) or a seam module, so they belong to the providers, sidebar and seam lanes.

## Build

- Deleted `apps/web/src/v1/lib/projectScriptTerminal{,.test}.ts` and
  `apps/web/src/v1/components/terminal/closingTerminals{,.test}.ts` with their lines in `scripts/v1-lift.d/scripts.txt`
  and `terminal.txt`, and the `closingTerminals.ts` entry in `apps/web/tsconfig.v1.json`.
- `scripts/v1-lift.d/palette.txt`: `ThreadContextDragGhost.tsx` is now `bridge:`. In place of the dead 25-line copy,
  `scripts/v1-lift.py` writes a two-line re-export of `seam/components/chat/ThreadContextDragGhost.tsx` at
  `components/chat/ThreadContextDragGhost.tsx`, and the matching redirect in `apps/web/vite-plugin-v1.ts` is removed
  (same module at runtime).
- Regenerated `docs/v1-lift-inventory.md`; updated the `docs/PROVENANCE.md` rows (folder counts, file rows, W5-S3 row).
  Write mode changed no GOAT 2 file outside this list.

Net: 12 files, +15 / -199 lines; 5 v1 files deleted (2 production, 2 test, 1 verbatim copy replaced by a generated
re-export). Lift: 1566 lifted, 230 bridges.

## Check (observed on the branch head)

- `python3 -B scripts/v1-lift.py --check`: 1566 lifted, 230 bridges, 69 externals, 0 problems.
- `pnpm -r typecheck`: exit 0 (includes `apps/web` `tsconfig.v1.json` and forge-helper `check-v1: OK; 238 aliases`).
- `pnpm check:ratchets`: pass. `pnpm check:i18n`: 0 problems. `pnpm check:parity`: 0 findings.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Production `vite build` with the module report: exit 0; `seam/components/chat/ThreadContextDragGhost.tsx` renders
  1671 bytes through the generated re-export; none of the deleted files is loaded.
- `vitest run --project unit` on `seam/goat2/palette`, `seam/goat2/composer/threadContextDrag.test.tsx`,
  `ui-state/shellPolish.test.tsx`, `v1/projectScripts.test.ts`, `v1/lib/projectScriptKeybindings.test.ts`,
  `seam/goat2/terminal`: 22 files, 145 tests passed.

NOT RUN: the full `apps/web` unit and browser suites, Playwright e2e, the desktop app (the change deletes unloaded code
and swaps one resolver redirect for the equivalent generated re-export), any Cargo build (TypeScript-only lane).

## Review (2026-12-11)

Independent review, gpt-6.1-terra (high), one round on `9f75040ecc`: PASS, no P0/P1/P2/P3. No remaining non-test
reference to the deleted modules; the palette import reaches the same seam export through the generated bridge and no
other importer used the old redirect; no further confirmed-dead file in scope. GOAT 1 consumers (`916b5ccc1b2`
`apps/web/src/components/chat/useChatTerminalActions.ts:219` reused idle terminals for project scripts,
`apps/web/src/components/terminal/useThreadTerminalActions.ts:140` kept closing ids out of reuse) were already absent
from GOAT 2 before this change, so no behavior is lost. The reviewer noted that the scratch import graph is regex-based
evidence, not proof of exhaustive reachability; the production build module report above is the stronger check.
