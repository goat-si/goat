# Web App.tsx split into src/app/

## Goal
`apps/web/src/App.tsx` (2,112 lines) becomes a thin public entry that re-exports `App`, `applyHostedOriginSceneGate`
and `BotChat` from cohesive modules under `apps/web/src/app/`, every one under 1,000 lines, with zero behavior change.

## Baseline & Audit Evidence
- Baseline `origin/goat2` c31eb00a89 (2026-12-08). Observed: `App.tsx` 2,112 lines; `Workspace` alone about 1,010 lines;
  `pnpm check:ratchets` file-lines-over-1000 15/15.
- Observed: unit tests that read the shell as source text (`ui-state/shellPolish.test.tsx`, `bot-home/BotOverviewTasks.test.tsx`,
  `planned/registry.test.ts`, `threads/darkModeSurfaces.test.ts`); `hosted/HostedSecurity.test.ts` reads `App.tsx` for the
  re-exported gate name and keeps working unchanged.

## Decisions
- Module map: `AppRoot.tsx` (scene gate, `App`, providers and app-wide mounts, face gallery), `Workspace.tsx` (the workspace),
  `rail.tsx` (`btn`, `railTrigger`, `railCount`, `useRailDestinationMeta`), `hostedGate.tsx` (hosted sign-in snapshot and
  full-screen hosted overlay as pure functions), `workspaceParts.tsx` (`WorkspaceCardSync`, `WithHostCards`, `botRowsEqual`,
  `Disconnected`), `BotChat.tsx` (`BotModelPicker`, `BotChat`, `TextButton`, `UserBubble`).
- Bodies moved verbatim by a line-range script; the rail destination `useMemo` moved into a custom hook called at the same
  spot with the same dependency list, so hook order and memo identity are unchanged. The hosted extractions are pure
  functions called inline, so the React tree is unchanged. Imports keep their original order, pruned per module.
- Source-scanning tests read `App.tsx` plus every `src/app/*.tsx` so their guards keep covering the moved code.
- `scripts/ratchets.json` is not lowered here (file-lines-over-1000 is now 14/15, LOWERABLE) to avoid conflicts with
  parallel split lanes; the coordinator can lock it in with `--lower`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_ts_r7_split_web_app_tsx | ts r7 split web lane | apps/web/src/App.tsx split | see lane report (2026-12-08) |

## Verification Proofs
- `pnpm --filter @goat2/web typecheck` -> exit 0; `tsc -p apps/web/tsconfig.json --noEmit --noUnusedLocals` -> no errors in
  `src/App.tsx` or `src/app/`.
- Sorted line diff of old `App.tsx` against `src/app/*.tsx` -> only imports, `export` prefixes, the three call-site lines
  and their wrapper signatures, and `../` lazy import paths differ.
- `pnpm run check:ratchets` -> pass (file-lines-over-1000 14/15, effect/memo/title counts unchanged).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Unit tests over the 31 files that import or read the shell: see lane report for counts.
NOT RUN: Rust builds (lane rule: TS-only on this machine); browser-project vitest and Playwright e2e.

## Open Gaps
- None known for this slice. PR is held for the `.2` release freeze.

