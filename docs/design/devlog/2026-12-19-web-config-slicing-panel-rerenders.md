# Web/Desktop config/provider atom slicing and panel re-render elimination

## Goal

Eliminate wasted React re-renders, redundant object allocations, and unnecessary synchronous layout reads across
desktop/web server configuration atoms and right/side panel surfaces during streaming, provider check-stamp ticks,
and unrelated state or forge updates.

Stacked on PR #6375 (`perf/idle-cpu-provider-churn`, commit `16e240ec56`).

## Audit Findings

Baseline: `origin/perf/idle-cpu-provider-churn` at `16e240ec56` (2026-12-18).

1. **Server config & provider atom churn**:
   - `apps/web/src/providerPort.ts` (`goat2ProvidersAtom`) decoded and published a fresh provider array on every
     `port.subscribe` callback even when entries were identical or differed only in `checkedAt` / `cliCheckedAt`.
   - `apps/web/src/state/server.ts` (`configValueAtom`) subscribed directly to `goat2ProvidersAtom` and rebuilt a fresh
     `Goat2ServerConfig` object on every tick/status refresh. Panels that only read `availableEditors`, `keybindings`,
     or `shellRevealInFileManager` subscribed to the whole `configValueAtom`.
   - `packages/client-runtime/src/state/server.ts` (`configValueAtom`) held shared closure state for `previousProviders`
     and rebuilt a fresh config object on `withFetchedWorkspaceSnapshots` merges without exposing sliced atoms or a
     check-stamp-stable provider atom.
   - `apps/web/src/state/environments.ts` (`useEnvironmentProviders`, `useEnvironment`, `useConnectedEnvironmentIds`)
     allocated fresh maps/arrays per render, subscribed to `providersValueAtom` instead of ignoring check stamps, and
     subscribed `useEnvironment(null)` to local `configValueAtom`.
   - `apps/web/src/state/entities.ts` (`useServerConfigs`, `useProject`) subscribed to `useForgePort` (re-rendering on
     every forge version bump / PR change / git action instead of only boolean forge availability) and subscribed
     `useProject` to `newThreadDraft` even for local or null refs.
   - `apps/web/src/state/pullRequests.ts` (`useSharedPullRequestSummary`) called `useForgePort` even when `live = false`
     (used by `RightPanelTab`'s pull-request icon), re-rendering PR tabs on every forge version bump.

2. **Panel & timeline re-render hotspots**:
   - `apps/web/src/components/chat/ThreadDetailsPanel.tsx`: subscribed to live `useThreadShell`, `useThreadProjection`,
     `useServerConfigs()`, and `providersValueAtom`, causing re-renders on every streamed token, noisy card update,
     check-stamp tick, and forge version bump.
   - `apps/web/src/components/RightPanelTab.tsx` (`PullRequestSurfaceIcon`): subscribed to `useProjects()`,
     `useServerConfigs()`, and `useSharedPullRequestSummary(..., false)` (which pulled `useForgePort`).
   - `apps/web/src/components/chat/V2LifecycleRow.tsx` (`EnvironmentSubagentAvatar`, `ProviderSwitchRow`,
     `ModelSwitchRow`): subscribed directly to full `providersValueAtom` and `settingsValueAtom`, re-rendering timeline
     rows on check-stamp ticks and unrelated provider or setting updates.
   - `apps/web/src/components/chat/CommandOutputPanel.tsx`: `useCommandOutputStreaming` subscribed to `useServerConfigs()`,
     and `useLayoutEffect` had no dependency array, forcing a `scrollHeight` layout read on every render regardless of
     whether output text changed.
   - `apps/web/src/components/chat/toolOutputDisplayCap.ts`: allocated fresh `new TextEncoder()` and `new TextDecoder()`
     instances on every call.
   - `apps/web/src/components/DiffPanel.tsx`, `apps/web/src/components/ThreadTerminalDrawer.tsx`,
     `apps/web/src/components/files/FilePreviewPanel.tsx`, `apps/web/src/components/files/BrowserDocumentFrame.tsx`,
     `apps/web/src/components/ProjectScriptsControl.tsx`: subscribed to the entire `serverEnvironment.configValueAtom`
     for a single field (`availableEditors`, `shellRevealInFileManager`, or `keybindings`).
   - `apps/web/src/palette/command-palette/usePaletteSession.tsx`: subscribed to full `useServerConfigs()` instead of a
     scoped single-environment config lookup.

## Changes

- **`packages/client-runtime/src/state/server.ts`**:
  - Replaced shared closure state in `configValueAtom` with per-registry `WeakMap` caching using
    `reuseUnchangedProviders` and `reuseUnchanged`.
  - Added and exported `providersIgnoringCheckedAtAtom`, `availableEditorsAtom`, `keybindingsAtom`, and
    `capabilitiesAtom`, plus re-exported `reuseUnchanged` and `reuseUnchangedProviders`.
- **`apps/web/src/providerPort.ts` & `apps/web/src/state/server.ts`**:
  - Added deep-equal structural reuse (`reuseUnchanged`) in `goat2ProvidersAtom` and exported `reuseUnchangedProviders`.
  - Added singleton-backed `providersIgnoringCheckedAtAtom`, `availableEditorsAtom`, `keybindingsAtom`, and
    `shellRevealInFileManagerAtom` (avoiding `Atom.family` retention of remote environment IDs).
  - Updated `configValueAtom` to read `providersIgnoringCheckedAtAtom` and reuse structurally unchanged `Goat2ServerConfig`
    instances per registry; updated `primaryServerProvidersAtom` to read `providersIgnoringCheckedAtAtom`.
- **`apps/web/src/state/environments.ts`, `apps/web/src/state/entities.ts`, `apps/web/src/forge/forgePort.ts`,
  `apps/web/src/state/pullRequests.ts`**:
  - Derived `environmentProvidersMapAtom` from `providersIgnoringCheckedAtAtom`, gated `useLocal` in `useEnvironment`,
    and returned a constant array from `useConnectedEnvironmentIds`.
  - Added `enabled` gating to `useForgeCapability` and added `useEnabledForgePort` (tracking enabled port identity
    without forge version churn).
  - Switched `useServerConfigs` to `useForgeCapability`, added `useServerConfig` and `useQuietThreadProjection`,
    narrowed `useProject` subscriptions, and switched `useSharedPullRequestSummary` to `useEnabledForgePort`.
- **Panel components**:
  - `ThreadDetailsPanel.tsx`: switched to `useQuietThreadShell`, `useQuietThreadProjection`,
    `useServerConfig(..., { trackForgeLinking: false })`, and `providersIgnoringCheckedAtAtom`.
  - `RightPanelTab.tsx`: narrowed `PullRequestSurfaceIcon` to `useServerConfig(..., { trackForgeLinking: false })` and
    gated `useProject(...)` only when `threadPullRequests` is enabled and `surface.host` is absent.
  - `V2LifecycleRow.tsx`: added equality-guarded derived atoms for `EnvironmentSubagentAvatar`, `ProviderSwitchRow`, and
    `ModelSwitchRow` backed by `providersIgnoringCheckedAtAtom`.
  - `CommandOutputPanel.tsx` & `toolOutputDisplayCap.ts`: narrowed `useCommandOutputStreaming`, added `[text]` dependency
    array to the scroll `useLayoutEffect`, and hoisted `TextEncoder`/`TextDecoder` singletons.
  - `DiffPanel.tsx`, `ThreadTerminalDrawer.tsx`, `FilePreviewPanel.tsx`, `BrowserDocumentFrame.tsx`,
    `ProjectScriptsControl.tsx`: switched from `configValueAtom` to `availableEditorsAtom`,
    `shellRevealInFileManagerAtom`, and `keybindingsAtom`.
  - `usePaletteSession.tsx`: switched to `useServerConfig(activeThread?.environmentId ?? null)`.

## Independent Review

- Round 1 independent read-only review (`gpt-6.3-astra`, `reasoningEffort: "high"`, `serviceTier: "default"`, commit
  `59bea36b53`): **0 P0, 0 P1**.
- Addressed P2/P3 feedback before final verification:
  - Added `useEnabledForgePort` so live `useSharedPullRequestSummary` handles enabled-to-enabled forge port swaps while
    still ignoring forge version bumps.
  - Replaced `Atom.family` wrappers around single-local-environment atoms in `apps/web/src/state/server.ts` with
    singleton local/empty atom dispatchers to avoid retaining arbitrary remote environment IDs.
  - Preserved non-empty `availableEditors` prop fallback in `FilePreviewPanel.tsx` when desktop editors list is empty.
  - Mounted `goat2ProvidersAtom` explicitly in `serverSlicing.test.tsx` and `panelRerenders.test.tsx` and asserted that
    provider updates actually land in `goat2ProvidersAtom` while isolated subscribers stay untouched.

## Verification

- Fail-first red run before implementation: 2/2 failed in `packages/client-runtime/src/state/server.slicing.test.ts`;
  4/4 failed in `apps/web/src/state/serverSlicing.test.tsx`; 5/5 failed in `apps/web/src/components/panelRerenders.test.tsx`.
- Post-fix runs on final code:
  - `pnpm --filter @goat2/client-runtime typecheck` -> exit 0.
  - `pnpm --filter @goat2/web typecheck` -> exit 0.
  - `pnpm --filter @goat2/client-runtime test src/state/` -> 143/143 test files passed (including `server.slicing.test.ts`
    and `serverConfigState.checkStamps.test.ts`).
  - `pnpm --filter @goat2/web test src/state/serverSlicing.test.tsx src/components/panelRerenders.test.tsx src/state/server.test.ts src/state/pullRequests.test.tsx src/state/quietThreadShell.test.tsx src/state/entitiesCollision.test.tsx src/components/chat/toolOutputDisplayCap.test.ts src/components/chat/CommandOutputPanel.cap.test.tsx src/components/RightPanelTabs.test.tsx src/components/RightPanelTab.sleeping.test.tsx src/providerPort.test.ts src/__tests__/seamContracts.test.ts src/timeline/timelineEmbeds.test.tsx src/changes/DiffPanelFallback.test.tsx src/components/ThreadTerminalDrawer.test.ts` -> 17/17 test files (unit + unit-compiled), 113/113 tests passed.
  - `pnpm lint:oxlint` -> 0 warnings, 0 errors (13,218 files).
  - `pnpm check:ratchets` -> 0 regressions.
  - `node scripts/check-discipline.ts origin/perf/idle-cpu-provider-churn HEAD` -> 0 findings.
  - `git diff --check` -> clean.
- `NOT RUN:` full `@goat2/web` unit suite (1,370 files) and Playwright/Vitest browser tests (`test:browser`); targeted
  unit + `unit-compiled` suites covering every modified state module and panel component ran and passed.
