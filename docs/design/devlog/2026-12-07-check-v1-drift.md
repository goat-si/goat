# check:v1 drift on goat2 (lane V1D)

## Goal
`pnpm --filter @goat2/forge-helper check:v1` (`node apps/forge-helper/scripts/check-v1.ts`) reports 0 problems on goat2
without loosening the check: every web file the forge helper reaches is recorded with its current hash and, when it
differs from GOAT 1, an adaptation note; `apps/forge-helper/tsconfig.v1.json` paths equal the projection of
`apps/forge-helper/src/v1Aliases.ts`.

## Baseline & Audit Evidence
Baseline origin/goat2 `0c6ebf3d8a` (2026-12-07), which already contains lane RP's #4211 (`766c8ed7d4`).

Observed on the baseline: `node scripts/check-v1.ts` in `apps/forge-helper` exits 1 with 4 errors: drifted web
references `apps/web/src/v1/packages/contracts/src/ipc.ts`, `keybindings.ts`, `project.ts`, and
"tsconfig.v1.json paths differ from v1Aliases.ts". `python3 scripts/v1-lift.py --check` reports 0 problems on the
same commit: the web lift records all three files as `adapted:` lines with their current SHA-256 in
`scripts/v1-lift.d/contracts.txt`. Only the forge helper's manifest (`apps/forge-helper/v1/manifest.json`,
`references`) still held the verbatim hashes from the forge pin `25cd07b7ba54` (same blobs as at `916b5ccc1b2`).

Introducing commits (observed: blob hash per commit with `git log` on each path):

| Drift | First commit | Later commits that moved it again |
|---|---|---|
| `ipc.ts` | `b12e229dc7` (browser_2150 spaces UI, 2026-12-03) | `b94ee305ed` (perf_1800_rb), `cda7a8d560` (rb3 spaces floor stall), `cc6881b539` (C-BR soft yield, 2026-12-06) |
| `project.ts` | `3acd73fc62` (df3 workspace_write minimum, 2026-12-03) | none |
| `keybindings.ts` | `3b30d09068` (ts_command_gaps_inbox, 2026-12-05) | none |
| tsconfig paths | `81e0650c32` (n18 device renderer, 2026-12-04), after `0e1b4014b1` had last regenerated them | `a5203caeb3`, `03051850f4`, `9d37699aad`, `c2ce096224` (new web aliases in `apps/web/src/v1/aliases.json`) |

Inferred from reading the workflows and gates: no CI job, `scripts/lane-merge.sh` or `scripts/train-precheck.sh`
runs the forge helper's `check:v1`, so web lanes that adapt a contract file or add a web alias never see it.

What the three adaptations change, and how the forge helper reaches them (observed: `diff` against GOAT 1 at
`25cd07b7ba54`, `rg` over `apps/forge-helper/src` and `apps/forge-helper/v1`). The forge helper imports only error
classes, provider kinds and types from the `@goat/contracts` barrel, but loading the barrel loads every contract module:
- `ipc.ts`: optional browser guest fields and idle tab close / human takeover bridge methods, all TypeScript
  interface members, erased at runtime.
- `project.ts`: `ProjectWriteFileInput` requires `threadId` and carries an optional `machine`. `rpc.ts` builds the
  `projects.writeFile` RPC from it at module load; no forge helper code sends or decodes that RPC.
- `keybindings.ts`: `KeybindingCommand` gains `inbox.open` and `workspace.nextNeedsAnswer`. `server.ts` builds the
  keybinding upsert schemas from it at module load; no forge helper code decodes or sends them.

Light check round 1 (codex gpt-6.1-terra xhigh, on `492fb89d8a`): REQUEST_CHANGES because the first notes said the
forge helper uses none of the changed symbols, which missed the module-load use through `rpc.ts` and `server.ts`.
Hashes, adaptation contents and the introducing commits were confirmed. The notes above and in the manifest now state the
module-load reach.

## Decisions
- Record the three web adaptations in the forge manifest (`targetSha256` plus an `adaptation` note pointing at the
  web lift record), the pattern the manifest already uses for `memoryLimits.ts` and `storageCleanupSettings.ts`.
  The web files stay as the web lanes adapted them.
- Regenerate the tsconfig paths with the check's own `--write-paths` (the documented regeneration path in
  `v1Aliases.ts`). The check itself is unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_check_v1_drift` | lane V1D | forge manifest references + tsconfig.v1.json paths | see PR |

## Verification Proofs
On the branch (base `0c6ebf3d8a`):
- `node apps/forge-helper/scripts/check-v1.ts` -> OK, 314 recorded files, 394 web references, 240 aliases, 0 errors.
- `python3 scripts/v1-lift.py --check` -> 1455 lifted, 249 bridges, 56 externals, 0 problems.
- `pnpm -r typecheck` -> exit 0 (includes both forge helper projects, `tsconfig.json` and `tsconfig.v1.json`).
- `pnpm check:ratchets` -> exit 0.

NOT RUN: forge helper tests (`pnpm --filter @goat2/forge-helper test`), vite build; no runtime code changed.

## Open Gaps
- P2: `check:v1` runs in no gate, so the next web adaptation of a contract file the forge helper reaches, or the
  next web alias, drifts it again. Next step (owner call, since it makes web lanes update the forge manifest): run
  `node apps/forge-helper/scripts/check-v1.ts` from a gate that web lanes already run (the forge helper's
  `typecheck` script or `pnpm check:ratchets`).
