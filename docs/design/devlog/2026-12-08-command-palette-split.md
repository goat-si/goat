# 2026-12-08 — CommandPalette split (lane goat2_ts_r4_split_command_palette)

Base: `origin/goat2` @ `8051f3b8a5d`. Class C3 (module boundary in an adapted v1 lift, lift and i18n tooling).

## What

`apps/web/src/v1/components/CommandPalette.tsx` (3,075 lines, an adapted GOAT 1 lift) keeps the public
`CommandPalette` export and its global shortcut effect (167 lines). The `OpenCommandPaletteDialog` body moved, unchanged
apart from formatting, into 14 modules under `apps/web/src/v1/seam/goat2/palette/command-palette/` (23-691 lines each):
contiguous runs of the old render body became hooks (`use*`, when they call hooks) or plain builders (`create*`/`build*`)
called in the old order, so hook order, effect order and closures are the same. Each section takes a `Pick` of the
earlier sections' return types and returns what later sections read (generated from the TypeScript checker's symbol
resolution; a forward reference across a section boundary aborts the generation).

One order change, behavior-neutral: the root `actionItems` pushes that came after the open-intent
`useEffectEvent`/`useLayoutEffect` pair now run before it, so the array is complete when `usePaletteActionItems`
returns and no later section mutates a value a compiled hook returned (React Compiler is on). Those pushes call no
hooks and the intent handler reads none of their values.

## Why the modules live in seam/ and what the tooling needed

- `scripts/v1-lift.py --check` resolves an adapted lift's imports to v1 files, seam modules or GOAT 2 code outside
  `src/v1`; a plain `components/command-palette/` folder is unresolvable. Seam is where GOAT 2 code inside the v1 tree lives.
- The lift derives `aliases.json`, `workspace-bridges.json`, `tsconfig.v1.paths.json` and the bridge re-exports from
  lifted files' imports. Moved out of the lifted file, the imports dropped `@goat/client-runtime/connection`,
  `thread-reference` and `thread-pull-request-compatibility` from the alias map (other seam files and a test still
  import them) and orphaned 22 bridge re-exports. New `split:<adapted path> <seam folder> <sha256>` line
  (`scripts/v1-lift.d/palette.txt`): the lift scans the folder's modules as part of that lift, and the SHA-256 pins the
  folder (file names and bytes) as the `adapted:` SHA used to pin the whole file (Terra review P2). Result: 1436 lifted,
  228 bridges, 56 externals, 0 problems, as before; only the generated inventory's importer rows changed.
  `scripts/test-v1-lift.sh` case 8 covers it (removing the line fails --check; a split: line without an adapted lift
  fails; a body-only change in a split module fails until the pin is recorded).

## Review

Terra (`gpt-6.1-terra`, xhigh), round 1 on `00c533d0ccd`: PASS, no P0/P1. AST comparison found all 263 original
top-level statements exactly once. P2 (split body not pinned) fixed in the follow-up commit.
- The hard-coded UI text gate skips lifted GOAT 1 files and covers seam; the moved GOAT 1 strings counted as new (11).
  `scripts/lib/web-i18n-hardcoded.ts` now also skips the `split:` folders, so coverage equals what it was inside the
  lifted file. The baseline was not touched.
- Ratchets: the two moved effects carry `ratchet-allow react-effect-hooks -- <reason>` (194/194).

## Verification

- `pnpm --filter @goat2/web typecheck` (tsc + tsc-v1): exit 0.
- `npx vitest run --project unit` on the 16 test files that touch the palette: 117 passed.
- `GOAT_V1_LIFT_SOURCE=<goat1 checkout> python3 scripts/v1-lift.py --check`: 0 problems; `scripts/test-v1-lift.sh`: ok;
  same harness with the `origin/goat2` script: fails (fail-before).
- `node --test scripts/lib/**/*.test.ts`: pass; `pnpm check:ratchets`: pass.

NOT RUN: Rust builds (TS-only lane, disk budget on this machine).

