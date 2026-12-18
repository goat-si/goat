# OPT-19: Real-iPhone QA UI/UX/A11y Fixes, Saved-Group 25-Cap & Visible-Only Child Row Ticks

- **Date:** 2026-12-18
- **Status:** Ready for stacked PR review & coordinator simulator screenshots
- **Branch:** `feat/opt-19-real-iphone-qa-a11y-polish`
- **Base / Stack:** Stacked on `#6386` (`origin/goat/b48cd47f` at `560114b6a8`)
- **Work Class:** C3 (crosses mobile i18n, UI components, L2-kit state, settings, workspace chrome, and thread list virtualization)

## Goal & Scope

Resolve all 5 real-iPhone QA and OPT-5 follow-up items cleanly in a single stacked PR on `#6386` without touching Rust crates or parallel lanes' reserved files (`paneVisibility.tsx`, `DisclosureRow.tsx`, `thread-swipe-actions.tsx`, `EnrichedMarkdownText.tsx`, `home-launch-splash.ts`, `patches/`, `pnpm-lock.yaml`):

1. **Device count wording mismatch**: Separate direct paired host counts from relayed fleet machine counts across `AccountMenuPopover`, `SettingsRouteScreen`, settings search, and all 9 mobile translation catalogs (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).
2. **VoiceOver / Accessibility role consistency**: Standardize bottom tab bars (`WorkspaceMuseDock`, `WorkspaceDock`) and tab toggles (`LibraryTabScreen`, `InboxTabScreen`) to `tablist` + `tab` + `accessibilityState={{ selected }}` across iOS and Android, while keeping Settings rows (`SettingsRow`, `ListRow`) and Account menu triggers (`AccountAvatarButton`, `WorkspaceTabHeader`) consistently `button`.
3. **Thread list row container accessibility activation**: Make every thread list row container cleanly activatable via VoiceOver / accessibility (`Menu` forwarding `accessibilityRole`, `accessibilityState`, `accessibilityActions`, `onAccessibilityTap`, and `activate` action through one open-menu + disabled guard; `RowPressable` wiring `accessible`, `onAccessibilityTap`, and `activate`) without breaking swipe gestures (`ThreadSwipeable`) or long-press context menus.
4. **OPT-5 open P2 — Saved / route-expanded launch group initial cap**: Keep saved or deep-linked expanded launch groups capped at the 25-row initial page window, emit zero-loaded `launch-group` + `launch-more` markers when `unsent > 0`, auto-read one initial `nextChildren` page while visible when fewer than 25 children are loaded locally, and re-arm cleanly across disconnect/reset/replace on the same reused `ProjectCardPager` without failure loops.
5. **Visible-rows-only relative time & running indicator updates for expanded launch child rows**: Gate expanded launch child (`depth > 0`) 1 Hz elapsed timers, native `AppActivityIndicator` spinners, and 1-minute relative time / snooze wake / snooze preset ticks on LegendList row viewability (`THREAD_LIST_ROW_VIEWABILITY_ID` + `itemVisiblePercentThreshold: 1` + `rowKey` container-recycle guard).

## Baseline & Audit Evidence (`560114b6a8`)

- **Wording mismatch**: `apps/mobile/src/features/workspace/AccountMenuPopover.tsx` showed `"{online} of {total} machines online"` using `workspace.environments` (direct paired hosts) and `apps/mobile/src/features/settings/SettingsRouteScreen.tsx` showed `"Machines"` with `savedConnectionsById.length`, while the Fleet header showed total fleet machines (e.g., `19 of 21 online` when paired to 1 Hub relaying 20 peers).
- **A11y roles**: `apps/mobile/src/features/workspace/WorkspaceMuseDock.tsx` and `apps/mobile/src/features/workspace/LibraryTabScreen.tsx` diverged on iOS (`tabbar` + `button`) vs Android (`tablist` + `tab`), while `apps/mobile/src/features/workspace/InboxTabScreen.tsx` used `tab` without a `tablist` container.
- **Row container activation**: Native `@react-native-menu/menu` (`MenuView`) wraps row pressables in a `UIButton` contentView that intercepts iOS Fabric VoiceOver focus (`RCTViewComponentView.isAccessibilityElement`), and `[RCTViewComponentView accessibilityActivate]` only invokes JS when `onAccessibilityTap` is wired on `MenuView`.
- **Saved-expanded launch groups**: `apps/mobile/src/features/threads/usePagedThreadList.ts` only called `nextChildren` inside user `toggleLaunched`, never on saved/route-expanded groups on initial mount; `apps/mobile/src/features/threads/threadListV2LaunchFold.ts` returned early when `children.length === 0` even when `unsent > 0`.
- **Offscreen child row ticks**: `apps/mobile/src/features/threads/threadListV2ListItems.ts` compared `timeLabel`, `snoozeWakeLabelText`, and `snoozePresetMinute` on all rows regardless of `depth`, and `ThreadListV2Nested` did not gate child rows on LegendList viewability.

## Key Decisions

- **L2-kit fleet count hook (`apps/mobile/src/state/use-fleet-machine-counts.ts`)**: Placed `computeFleetMachineCounts`, `useFleetMachineCountsForEnvironments`, and `useFleetMachineCounts` in `src/state/` (`L2-kit`) instead of importing `features/fleet/useFleetMachines` from `features/workspace` and `features/settings`. Preserves the `frontend-layer-violations` ratchet (`0 / 0`) and avoids subscribing Account menu and Settings to heavy fleet inbox/thread/hot-shell atoms.
- **Localized search alias for renamed Settings row**: Added optional `searchTerms` to `SettingsSearchRow` (`apps/mobile/src/features/settings/settings-search.ts`) and passed `gt("Machines")` on `SettingsEnvironments` so queries using the former localized label (e.g., Korean `기기`) continue matching `Paired hosts` / `연결된 호스트`.
- **LegendList 3.3.5 viewability contract (`apps/mobile/src/features/threads/thread-list-row-visibility.tsx`)**: LegendList 3.3.5 publishes to `containerId + viewabilityConfig.id` and subscribes via `containerId + (configId ?? "")`. Using explicit `THREAD_LIST_ROW_VIEWABILITY_ID = "thread-list-row-visibility"` in both places avoids the `NaN` vs `""` mismatch, `itemVisiblePercentThreshold: 1` requires positive viewport overlap, and `rowKey` tracking prevents stale visibility leaks across recycled containers.
- **React Compiler compatibility (`apps/mobile/src/components/ui/Menu.tsx`)**: Extracted long-press accessibility prop wiring into module-level `applyLongPressAccessibilityMenuProps` so `Menu.tsx` compiles with zero React Compiler bailouts.

## Independent Review Log (`codex/gpt-6.3-astra`, `reasoningEffort: "high"`, `serviceTier: "default"`)

- **Round 1 (on `6902a78e2a`)**:
  - **P0:** None.
  - **P1 (fixed in `91d1bf46a8`):** LegendList 3.3.5 `containerId + config.id` (`NaN`) vs `containerId + (configId ?? "")` mismatch in `thread-list-row-visibility.tsx`; fixed with explicit matching `THREAD_LIST_ROW_VIEWABILITY_ID`, positive `itemVisiblePercentThreshold: 1`, `rowKey` recycle guard, and real LegendList key-formula dispatch test.
  - **P2 (fixed in `91d1bf46a8`):** Zero-loaded launch parent with `unsent > 0` (`threadListV2LaunchFold.ts`); snoozed expanded child wake labels ticking offscreen (`threadListV2ListItems.ts`, `thread-list-v2-items.tsx`); localized former `Machines` query alias (`settings-search.ts`, `SettingsRouteScreen.tsx`).
  - **P3 (fixed in `91d1bf46a8`):** Unified open-menu + disabled guard across outer/inner `Menu` accessibility activation + mirrored `disabled` state (`Menu.tsx`); `accessibilityValue` for badges in `AccountMenuRow` (`AccountMenuPopover.tsx`).
- **Round 2 (on `91d1bf46a8`)**:
  - **P0:** None. Confirmed Round 1 LegendList P1 resolved against installed LegendList 3.3.5 `.js`/`.mjs`.
  - **P1 (fixed in `fd1dad16b3`):** React Compiler bailout (`Invariant Ref type environment did not converge`) in `apps/mobile/src/components/ui/Menu.tsx` caught by `reactCompilerCoverage.test.ts`; fixed by extracting `applyLongPressAccessibilityMenuProps` and verified via `reactCompilerCoverage.test.ts` (`2160/2160` passing).
  - **P2 (fixed in `fd1dad16b3`):** Re-arm initial launch-group read on the same reused `ProjectCardPager` across disconnect/reset/replace when children survive in memory (`usePagedThreadList.ts`, tested in `usePagedThreadList.launchGroups.test.tsx`), plus out-of-order stale-key `false` token guard in `thread-list-row-visibility.tsx`.

## Active Commits

- Base (`origin/goat/b48cd47f`): `560114b6a8`
- Initial implementation: `6902a78e2ad0243d35b63b07cdb91f04f64bc241`
- Round 1 review fixes: `91d1bf46a8f20a8dbf6c3785f00c44c9e3b02484`
- Round 2 review fixes: `fd1dad16b398eb39aec89d21cce24ee54487c30f`

## Verification Proofs (Fresh on `fd1dad16b3`)

- `pnpm --filter @goat/mobile typecheck` — **PASS** (exit 0)
- `pnpm lint:oxlint` — **PASS** (`0 warnings and 0 errors` on 13,225 files)
- `pnpm --filter @goat/mobile exec vp test run src/reactCompilerCoverage.test.ts src/state/use-fleet-machine-counts.test.tsx src/features/workspace/AccountMenuPopover.test.tsx src/features/settings/SettingsRouteScreen.test.tsx src/features/workspace/realIphoneQaA11y.test.tsx src/features/workspace/WorkspaceMuseDock.test.tsx src/features/workspace/LibraryTabScreen.test.tsx src/features/threads/launchPages.test.ts src/features/threads/usePagedThreadList.launchGroups.test.tsx src/features/threads/threadListV2.launchFold.test.ts src/features/threads/threadListV2ListItems.test.ts src/features/threads/expandedLaunchChildVisibility.test.tsx src/i18n/catalogs.test.ts src/hermesRuntimeSafety.test.ts src/hermesBuiltins.test.ts src/startupModuleGraph.test.ts` — **PASS** (`16/16` test files, `2,405/2,405` tests including `reactCompilerCoverage` `2,160/2,160`, `i18n/catalogs` `11/11`, `hermesRuntimeSafety` `5/5`, `hermesBuiltins` `2/2`, `startupModuleGraph` `136/136`)
- `pnpm check:ratchets` — **PASS** (exit 0; `frontend-layer-violations: 0 / 0`, zero regressions across all ratchets and unwired seams)
- `node scripts/check-discipline.ts origin/goat/b48cd47f HEAD` — **PASS** (`discipline: 0 finding(s)`)
- `git diff --check` — **PASS** (exit 0)
- `git merge-base --is-ancestor origin/goat/b48cd47f HEAD` — **PASS** (exit 0)

### NOT RUN

- `NOT RUN:` Release Hermes iOS Simulator / real-iPhone VoiceOver verification and simulator PR evidence screenshot capture (assigned to coordinator per OPT-19 directive; verify bottom tab bar VoiceOver announcement and thread row double-tap activation on device/simulator).
- `NOT RUN:` Full 1,224-file `@goat/mobile` Vitest run (352/353 files passed prior to Round 1 fixes with the 1 fixture bug fixed and re-verified; final head verified across all 16 directly impacted + compiler/Hermes/i18n/startup suites).
