# PART HOT W4 lanes W2-W6: GOAT 2 call sites onto the `@v1/*` seam entries

## Goal
Move the inward `apps/web/src -> src/v1` path imports listed for W2-W6 in [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §6
onto `@v1/surfaces` and the W1 narrow entries (`@v1/solar`, `@v1/rail-prefs`, `@v1/ui-helpers`, PR #4638), with no
behavior or visual change. Out of scope: `apps/web/src/v1/components/**` (W7), `apps/web/src/host/client/*` and
`projectScripts` (a sibling lane edits them), `scripts/ratchets.json`.

## Baseline & Audit Evidence
- Base `origin/goat2` `48865a7231` (2026-12-09, W1 landed). Observed: `python3 docs/lanes/PART_HOT_W4_measure.py seam` ->
  59 inward imports in 53 files (34 production); 52 files without the allow-listed `main.tsx`.
- Observed: `tsconfig.v1.json` reaches `providers/context.tsx`, `providers/hostProviderPort.ts` and `ui-state/uiState.ts`
  through seam imports, and there `@v1/surfaces` has no path and `@v1/rail-prefs` resolves to the implementation
  (`railPrefsEntry.ts`), which did not export the two rail types. A plain specifier swap in those files failed the v1
  typecheck (TS2307, TS2305).

## Decisions
- W2: the 12 solar importers use `@v1/solar`.
- W3: the provider port types (`ProviderPortMethod`, `ProviderPortStream`, `ProviderPortEntry`, `ProviderPortShape`)
  move to `apps/web/src/providers/providerPortTypes.ts`, and `surfaces.types.ts` re-exports them. The two providers files
  then import from beside them, in both typechecks. The two plan-mode tests take `V1ComposerEditorHandle` from
  `@v1/surfaces` (tests are not in the v1 typecheck).
- W4: `uiState.ts` uses `@v1/rail-prefs` (never `@v1/surfaces`); `railPrefsEntry.ts` re-exports
  `Goat2RailDestinationId` and `Goat2RailPrefs` from its declarations for the v1 typecheck. `observeResize`,
  `observeVisibleAnimation`, `dispatchPreviewAction` and `isBrowserSurfaceFocused` come from `@v1/ui-helpers`.
- W5: `PrActionScope`, `Milestone` and `MilestoneCandidates` are declared in `apps/web/src/host/forgePrActionTypes.ts`;
  `v1/seam/goat2/forge/forgePrActionsPort.ts` re-exports them; `host/demoPullRequests.ts` and `host/fake-host/types.ts`
  import them there. `host/client/forge.ts:209`, `:214` stay for the sibling lane (one-line change each: import from
  `../forgePrActionTypes.ts`).
- W6 and the remaining tests: `surfaces.types.ts` declares, and `surfaces.ts` re-exports unchanged (`typeof Api.X`),
  what single callers and their tests took by path: `openPaletteProject`, `useFleetLoad`, `machineSample`,
  `pushSidebarUndo`, `CHAT_LANE_PADDING`, `parseStandaloneComposerSlashCommand`, `formatCloneFailureMessage`, the agent
  cursor settings functions, `useCuaCopy`, `useEscEmergencyStop`, `deriveThreadComputerUseStatus`, the person-hold store
  and functions, `countFleetUpdateMachines`, the `ForgePort` type and `useV1Navigate`.
- `agents/AgentDetail.tsx` navigates with `useV1Navigate` (v1's `useNavigate` through `@v1/surfaces`), which reaches the
  GOAT 2 frame through `setV1Navigator` as before. Moving it onto `setUi` would need a prop chain through
  `AgentsSurface` and `agentsPanel` and changes settings scope preservation, so it is not done here.
  `AgentDetail.cua.test.tsx` observes the navigation through `setV1Navigator` and expects
  `{ pathname: "/settings/computer-use", hash: "", search: {} }` (before: `{ to: "/settings/computer-use" }` on the
  shim's navigator); `nativeAgentDetail.test.tsx`'s `@v1/surfaces` mock gains `useV1Navigate`.
- Left as allow-list candidates: `bot-home/BotChatGrokRhythm.browser.test.tsx`, `bot-home/BotReadReceipt.browser.test.tsx`
  and `shell/overlayScrollbars.browser.test.ts` import `../v1/index.css` (and `../v1/seam/v1-entry.css`), the stylesheets
  `main.tsx:5-6` loads, so their layout matches the app. Lane R can allow-list them with `main.tsx`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_w2_w6_web_v1_inward_imports` | PART_HOT W4 lanes W2-W6 | call sites, seam declarations | code `45665c6b53` (2026-12-09) |

## Verification Proofs
Observed on `45665c6b53`:
- `python3 docs/lanes/PART_HOT_W4_measure.py seam` -> 9 inward imports in 5 files (2 production): `main.tsx` (allow-list),
  `host/client/forge.ts` (sibling lane), the three stylesheet browser tests. `web-v1-inward-imports` 52 -> 4.
- `pnpm --filter @goat2/web typecheck` (`tsconfig.json`, then `tsconfig.v1.json`) -> exit 0.
- `vitest run --project unit` on `src/{agents,app,auth,bot-home,fleet,host,hosted,onboarding,popup,providers,pulls,settings,threads,ui-state}`,
  `src/v1/seam/goat2/narrowEntries.test.ts`, `src/v1/seam/goat2/forge`: 343 files, 2389 tests, 2 failed. One was
  `nativeAgentDetail.test.tsx` (its mock lacked `useV1Navigate`; fixed, rerun passes). The other,
  `host/remoteThreadOps.test.ts` (`mcp_app_request` in the wire schema), fails the same way on the base files
  (`git checkout origin/goat2 -- apps/web/src`, 1 failed / 22 passed; restored).
- `vitest run --project browser` on the four GOAT 2 browser tests and `GithubAppSignInCard`, `AgentDetailRender`,
  `AgentsSurface`, `SettingsFleetIA` browser tests -> 8 files, 42 tests passed.
- `pnpm check:ratchets` -> exit 0. `node scripts/check-discipline.ts origin/goat2` -> 0 findings.
  `python3 scripts/v1-lift.py --check` -> 0 problems.

NOT RUN: full web unit and browser suites; `pnpm build`; lint (the repository has no lint script).

## Open Gaps
- `host/client/forge.ts` (sibling lane) and the three stylesheet browser tests keep their inward imports (above).
- The lane R ratchet `web-v1-inward-imports` is not on `origin/goat2` yet; its rule should allow-list the stylesheet tests.
