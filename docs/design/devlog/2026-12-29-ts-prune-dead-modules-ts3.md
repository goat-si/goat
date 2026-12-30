# TS Prune: Dead Modules and Zero-Consumer Exports (`PR-TS-3`)

## Goal
Eliminate shadow dead TypeScript modules and zero-production-consumer exports in `apps/web` and
`packages/goat2-client`, clean up dead-only unit tests and re-export declarations, and tighten
`scripts/unwired-seams-baseline.json` with zero visual UI changes and zero Cargo builds.

## Baseline & Audit Evidence
- Base commit: `4bc33b8cce` (`origin/goat2`, 2026-12-29).
- Observed via repository-wide `git grep` across `apps/`, `packages/`, and `scripts/` before every
  deletion, plus `node scripts/audit-unwired-seams.ts`:
  - **Deleted 0-production-consumer files (6 production modules + 2 dead-only test files):**
    - `apps/web/src/providers/providerUpdateNoticeText.ts` + `providerUpdateNoticeText.test.ts` (0 prod consumers).
    - `apps/web/src/components/settings/CodexSetupSection.types.ts` (0 consumers; removed entry from `apps/web/v1-lift-manifest.json`).
    - `apps/web/src/agents/select.ts` + `select.test.ts` (0 prod consumers; removed dead `filterAgents`-only test from `apps/web/src/agents/AgentsSurface.test.ts` and replaced 3 `filterAgents` helper assertions in `apps/web/src/agents/project.test.ts` with direct `entries.filter(...)`).
    - `packages/goat2-client/src/shared/composerPullRequestMatches.ts` (0 consumers; removed `./composer-pull-request-matches` export from `packages/goat2-client/package.json`).
    - `packages/goat2-client/src/shared/pullRequestEditing.ts` (0 consumers; removed `./pull-request-editing` export from `packages/goat2-client/package.json`).
    - `packages/goat2-client/src/shared/reviewGuideTour.ts` (0 consumers; removed `./review-guide-tour` export from `packages/goat2-client/package.json`).
  - **Pruned 0-production-consumer exports (30 value exports across 7 modules):**
    - `apps/web/src/session-logic.ts` (8 dead exports + dead local helpers/interfaces `planItemTime`, `toLatestProposedPlanState`, `ActivePlanState`, `LatestProposedPlanState`): `deriveActiveWorkStartedAt` (duplicate of `@goat2/client` `orchestrationTiming.ts`), `derivePendingApprovals`, `derivePendingUserInputs`, `deriveActivePlanState`, `selectComposerTasksPlan`, `findLatestProposedPlan`, `hasActionableProposedPlan`, `selectHandoffImageResources`.
    - `apps/web/src/surfaces.ts` + `surfaces.composer.types.ts` + `surfaces.screens.types.ts` (8 dead re-exports): `countFleetUpdateMachines`, `deriveStopAgentsTargetsForChildren`, `deriveThreadComputerUseStatus`, `getAgentCursorSettings`, `getHostAgentCursorSettings`, `noteBrowserOwner`, `notePersonInput`, `usePersonHeldBrowserTabs`. Updated 5 test files (`host/agentCursor.test.ts`, `host/fleetUpdateProbe.test.ts`, `settings/ComputerUseCursorSettingsCard.test.tsx`, `threads/ThreadMode.cua.test.ts`, `threads/threadStateParity.test.tsx`) to import directly from their owning production modules.
    - `apps/web/src/components/ThreadNotificationCoordinator.logic.ts` + `.test.ts` (4 dead exports): `createApprovalNotificationGate`, `notificationAttention`, `feedOwnedApprovalThreads`, `approvalHandoffShownBy`; kept `createThreadNotificationGate` and its full test suite.
    - `apps/web/src/browserHistoryStore.ts` + `.test.ts` + `browser/V1BrowserTabControls.test.tsx` (3 dead exports + dead store actions `setTitleForUrl`/`removeUrl` and `titleLookupKey`): `recordTitleForThread`, `removeUrlForThread`, `readThreadRecentHistory`.
    - `apps/web/src/addProject.ts` + `.test.ts` + `appErrors.i18n.test.tsx` (2 dead exports + `AddProjectDeps`): `addProject`, `addProjectFromFolder`; kept `latestOpenThreadOf` (imported by `apps/web/src/palette/useHandleNewThread.ts`) and its test coverage.
    - `apps/web/src/components/sideChat/sideChat.logic.ts` + `.test.ts` (2 dead exports): `resolveSideChatOpen`, `canOpenSideChat`.
    - `packages/goat2-client/src/shared/cloudMachines.ts` + `.test.ts` + `packages/shared/src/clientContractParity.test.ts` (3 dead exports un-exported and kept internal for `identifyBoatMachine`): `CLOUD_MACHINE_ALIAS_PREFIX`, `hasCloudMachineAliasPrefix`, `boatMachineStatus`. Contract parity and lifecycle tests preserved through `identifyBoatMachine`.
  - **Baseline tightened:** `scripts/unwired-seams-baseline.json` `ts-unreached-modules` lowered from `450` to `418` (`-32` items).

## Decisions
1. **Keep `identifyBoatMachine` (`packages/goat2-client/src/shared/cloudMachines.ts`) and `findRemoteShell` / `presentRemoteLaunches` (`packages/goat2-client/src/shared/remoteLaunches.ts`) exported in this PR:**
   - Observed: `packages/goat2-client/runtime/state/fleet.ts` (lines 18, 25, 663, 670, 761, 765, 818) imports these 3 functions and is compiled by `packages/goat2-client/runtime/tsconfig.json` and exercised by `packages/goat2-client/runtime/state/fleet.test.ts`.
   - `runtime/state/fleet.ts` is outside `PR-TS-3`'s write scope (it only receives `import type` from `apps/web/src/components/fleet/FleetGraph.tsx`, `fleetTelemetry.ts`, and `apps/web/src/fleet/fleetAdapter.ts`, which is why `audit-unwired-seams.ts` flags its 6 runtime exports and its transitive imports). Deleting those 3 exports without pruning `runtime/state/fleet.ts` would break `@goat2/client` typecheck and tests.
   - Decision: un-export the 3 genuinely unreferenced exports in `cloudMachines.ts` (`CLOUD_MACHINE_ALIAS_PREFIX`, `hasCloudMachineAliasPrefix`, `boatMachineStatus`), leave `identifyBoatMachine` and `remoteLaunches.ts` intact, and track `runtime/state/fleet.ts` + those 3 exports as a follow-up slice.
2. **Do not touch `scripts/ratchets.json`:** deleting `CodexSetupSection.types.ts` lowered `web-components-dir-files` from `655` to `654` (`[LOWERABLE]`), but leaving `scripts/ratchets.json` untouched avoids unnecessary merge conflicts during Stage 2 batching.
3. **Drop `apps/web/src/agents/select.ts` and `apps/web/src/providers/providerUpdateNoticeText.ts` (resolving prior hold in `docs/design/devlog/2026-12-28-mem-sweep-w4-web-desktop.md:27-29`):**
   - `2026-12-28-mem-sweep-w4-web-desktop.md:27-29` previously kept both files pending a wire-or-drop decision. Neither module has any shipped production consumer in GOAT 2 web (`V1AgentsDetailsSection` has its own comparators; GOAT 2 web's model picker has no consumer of `providerUpdateNoticeText`, whereas GOAT 1 rendered the provider-update notice in `916b5ccc1b2 ModelPickerContent.tsx:663`).
   - Decision (`PR-TS-3`): delete both dead modules and their dead-only tests per Swap-and-Delete; record the GOAT 1 provider-update notice parity gap under Open Gaps so any future wiring builds directly against live model-picker i18n rather than keeping dead regex parsers.
4. **Zero source-file overlap with concurrent TS dedup PRs:** touched zero source files from PR #7784 (landed in train #2), PR #7806, or `providerManifest.ts`. Both this PR and PR #7806 remove distinct deleted entries from `apps/web/v1-lift-manifest.json` in disjoint hunks (`git merge-tree` clean).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ts-prune-dead-modules-and-exports` | `PR-TS-3` lane | Dead TS modules, 0-prod-consumer exports, baseline tightening (`450 -> 418`) | Code commit `5ba1acc8cb` + devlog polish tip (2026-12-29) |

## Verification Proofs
All checks run locally with ZERO Cargo builds:
- `node scripts/audit-unwired-seams.ts --update-baseline` -> PASS (`ts-unreached-modules: 450 -> 418`, 0 regressions).
- `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/client test` -> PASS (`371/371` test files, `5068/5068` tests).
- `pnpm --filter @goat2/shared typecheck && pnpm --filter @goat2/shared test` -> PASS (`30/30` test files, `317/317` tests).
- `pnpm --filter @goat2/desktop typecheck` -> PASS.
- `pnpm --filter @goat2/web typecheck` -> PASS.
- `node apps/web/scripts/check-web-flat.mjs` -> PASS (`7613` files, manifest valid, Tailwind coverage clean).
- Targeted `@goat2/web` Vitest (`15` test files across `agents/`, `addProject`, `appErrors.i18n`, `browserHistoryStore`, `V1BrowserTabControls`, `ThreadNotificationCoordinator.logic`, `sideChat.logic`, `host/agentCursor`, `host/fleetUpdateProbe`, `ComputerUseCursorSettingsCard`, `ThreadMode.cua`, `threadStateParity`, `timeline/projectThread`) -> PASS (`15/15` test files, `186/186` tests).
- `node apps/web/scripts/check-entry-bundle.mjs` -> PASS (`entry JS: 3,893,162 B raw, 1,199,728 B gzip`, `0` lazy English keys in entry, all first-frame and feature budgets green).
- `pnpm check:i18n` -> PASS (`9` languages, `17111` keys, `0` missing/problems/hardcoded).
- `pnpm check:frontend` -> PASS (`0` violations, `0` stale).
- `pnpm check:ratchets` -> PASS (`ts-unreached-modules 418 / 418`, `0` failures).
- `python3 scripts/check-layers.py --manifests` -> PASS (`80` crates, `0` violations).
- `pnpm lint:oxlint` -> PASS (`0` warnings, `0` errors across `10651` files).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)` on `5ba1acc8cb` and final tip).
- Independent cross-model pre-PR review R1 (`codex` / `anthropic/claude-opus-5-6` `high`, `runtimeMode: "full-access"`, reviewing `5ba1acc8cb` vs `4bc33b8cce`) -> **APPROVED** (`0` P0, `0` P1; both P2 devlog documentation items addressed before opening PR; P3 follow-ups logged below).
- `NOT RUN:` Cargo builds/tests (Rust untouched; zero-Cargo host constraint), full `@goat2/web` Vitest suite, Playwright/browser E2E suites (non-visual TS dead-code prune), native iOS/Android builds.

## Open Gaps
- P2 follow-up: `packages/goat2-client/runtime/state/fleet.ts` (6 unreached runtime exports; web only uses `import type` from it) still imports `identifyBoatMachine` (`cloudMachines.ts`) and `findRemoteShell` / `presentRemoteLaunches` (`remoteLaunches.ts`). Once `runtime/state/fleet.ts` runtime code is pruned or split into types-only, those remaining 3 exports can be deleted cleanly.
- P2 parity note: GOAT 1 showed the localized provider-update notice in its model picker (`916b5ccc1b2 ModelPickerContent.tsx:663`); GOAT 2 web currently has no shipped caller for it (deleted dead parser `providerUpdateNoticeText.ts`).
- P3 fix-forward polish (from R1 review):
  - 4 now-unreferenced i18n keys across 9 locales (`appError.chooseFolderNeedsApp`, `composerView.updateBlocked`, `composerView.updateHomebrew`, `composerView.updateToUse`).
  - `apps/web/src/lib/threadState.ts:44` (`subagentRequest` has 0 remaining importers, still in baseline).
  - `packages/goat2-client/runtime/state/models.ts:411` (`resolveThreadWorkingStartedAt` now used only by `cardShell.test.ts`).
  - `apps/web/src/surfaces.ts` + `surfaces.screens.types.ts` (`reloadPersonHoldsForTests` re-export has 0 remaining importers after `agentCursor.test.ts` switched to direct import).
  - `apps/web/src/browserHistoryStore.test.ts` (add a seeded persisted-title revisit assertion for `upsertHistoryEntry`).
  - `docs/PROVENANCE.md:975,2827` (stale references to removed `resolveSideChatOpen` / `addProject`).
