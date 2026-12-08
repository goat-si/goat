# R3 Mobile Legacy Cleanup (`@clerk/expo`, `goat-websocket`) and Mobile i18n `H1`

## Goal

Remove unreachable v1 Clerk dependencies (`@clerk/expo`, `@clerk/expo-native-components`, `expo-auth-session` if proven unused, and Clerk-only dead UI/theme artifacts) and the redundant iOS `goat-websocket` native module from `apps/mobile`, while closing high-impact hardcoded English UI text (`H1`), upgrading the mobile i18n contract test to an AST scanner, and keeping all 9 shipped mobile locale catalogs (`en`, `es`, `zh`, `pt-BR`, `fr`, `de`, `ja`, `ko`, `ru`) synchronized with zero collisions against parallel mobile/client lanes.

## Baseline & Audit Evidence

Baseline: `origin/goat2` `124cbe6f249` (`124cbe6f24979bf24c765397f1c2b49bdfd8d172`, 2026-12-08).
Work class: **C3** (removes npm/native dependencies, updates `pnpm-workspace.yaml` and `pnpm-lock.yaml`, modifies mobile routing/providers and 9 locale catalogs).

### 1. `@clerk/expo` & `@clerk/expo-native-components` (observed via source & research audit)

- `packages/v1/shared/src/goatConnect.ts:6` hardcodes `GOAT_CONNECT_ENABLED = false`; `apps/mobile/src/features/cloud/publicConfig.ts:60-66` returns null Clerk/relay config whenever Connect is disabled.
- `apps/mobile/app.config.test.ts:130-136` already asserts that `@clerk/expo` is absent from Expo plugins and `extra.clerk` is undefined.
- Direct production imports of `@clerk/expo` / `@clerk/expo/native-components` / `@clerk/expo/token-cache`:
  - `apps/mobile/src/features/cloud/CloudAuthProvider.tsx:1-2`
  - `apps/mobile/src/features/cloud/cloudAccountService.ts:1` (type-only `ReturnType<typeof getClerkInstance>`)
  - `apps/mobile/src/features/cloud/AccountDeletionSection.tsx:1`
  - `apps/mobile/src/features/cloud/ConnectOnboardingRouteScreen.tsx:7`
  - `apps/mobile/src/features/connection/CloudEnvironmentRows.tsx:8`
  - `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:4`
  - `apps/mobile/src/features/settings/SettingsAuthRouteScreen.tsx:1-6`
  - `apps/mobile/src/features/settings/SettingsRouteScreen.tsx:25`
  - `apps/mobile/src/features/settings/SettingsNotificationsRouteScreen.tsx:6`
- Manifest, lockfile, patch, and theme footprints:
  - `apps/mobile/package.json:56-57` (`@clerk/expo`, `@clerk/expo-native-components`) and `:108` (`expo-auth-session`, declared only as an optional peer of `@clerk/expo`, zero source/config imports in repo).
  - `pnpm-workspace.yaml:30,83,119,189` and `patches/@clerk__expo-native-components@0.4.0.patch`.
  - `apps/mobile/clerk-theme.json` and `apps/mobile/scripts/generate-uniwind-themes.mts:26,176-215,225-232,263-273` (`--color-clerk-*` vars only consumed by `AccountDeletionSection.tsx` and `GoatConnectProfilePage.tsx`).
- Non-Clerk code that must stay intact:
  - `apps/mobile/src/features/cloud/cloudAccountService.ts` owns kept-summary account observation/purge and agent-awareness teardown (`keptSummaryPersistence.test.tsx:280,496-515`). Replace the `@clerk/expo` type import with a structural `CloudAuthClient` interface extending `CloudAccountSource` and keep its unit/lifecycle tests.
  - `apps/mobile/src/features/cloud/dpop.ts`, `managedRelayLayer.ts`, `publicConfig.ts`, and `packages/v1/client-runtime/src/relay/` stay intact (`apps/mobile/src/lib/runtime.ts:7-9`).
  - `apps/mobile/src/features/cloud/CloudAuthProvider.tsx` startup cleanup (`releaseAgentAwarenessRelayTokenProvider()` and `setManagedRelaySession(appAtomRegistry, null)`) must stay active and covered by `CloudAuthProvider.disabled.test.tsx` (without importing `@clerk/expo`).

### 2. `apps/mobile/modules/goat-websocket` (observed via source & research audit)

- GOAT 2 mobile host traffic exclusively uses `apps/mobile/modules/goat-pen` (`PenSocket` in `apps/mobile/src/connection/penSocket.ts:5,312`, wired in `apps/mobile/src/connection/platform.ts:326-328` and `packages/v1/client-runtime/src/connection/driver.ts:321-346`).
- `apps/mobile/src/lib/runtime.ts:14,26,34` still provides `Socket.WebSocketConstructor` to satisfy `@goat/client-runtime` (`packages/v1/client-runtime/src/rpc/session.ts:211`, `outdatedHostUpdate.ts:83`).
- `apps/mobile/src/lib/webSocketConstructor.ts:5-6` already supplies `Socket.layerWebSocketConstructorGlobal` (used on Android and web). `apps/mobile/src/lib/webSocketConstructor.ios.ts` and `apps/mobile/modules/goat-websocket/` only wrapped iOS `URLSessionWebSocketTask` for v1 `permessage-deflate` compression (`docs/lanes/goat2_mobile_direct_tailscale.md:43`).
- `apps/mobile/modules/goat-pen/tests/swift/run.sh:8-9` compares `goat-pen/ios/InboundBatcher.swift` against `goat-websocket/ios/InboundBatcher.swift`; `goat-pen/ios/InboundBatcher.swift:9` carries a comment referencing that twin pod.

### 3. Mobile i18n `H1` (observed via source & research audit)

- Observed baseline run: `pnpm --filter @goat/mobile exec vp test run --project unit src/i18n/catalogs.test.ts` -> 4/4 passed.
- All 9 catalogs (`en`, `es`, `zh`, `pt-BR`, `fr`, `de`, `ja`, `ko`, `ru`) currently have 2,273 keys with 0 key-set diffs and 0 Korean banned-term violations (`제공업체`, `공급자`, `포크`).
- `apps/mobile/src/i18n/catalogs.test.ts:19-44` uses a narrow regex matching only bare `gt("...")` calls with double quotes and `$context` only as the first object property; it misses translator aliases, single-quoted or static template literals, and non-first `$context`.
- Confirmed hardcoded English strings in high-impact live non-preview mobile UI surfaces:
  - `apps/mobile/src/features/threads/thread-list-v2-items.tsx` (`Draft`, `Retry`, `Arrange threads…`, `Rename`, `Snooze`, `Archive`, etc.)
  - `apps/mobile/src/features/threads/ThreadGitControls.tsx` (terminal, files, git action labels)
  - `apps/mobile/src/features/goat-bot/MobileBotRosterPanel.tsx` (`Edit`, `Share setup`, `Show`/`Hide`, `Delete`, `Cancel`, `Restore`, `Retry`, offline unavailability copy)
  - `apps/mobile/src/features/goat-bot/useMobileThreadFollowMenu.tsx` (follow menu labels)
  - `apps/mobile/src/features/home/HomeScreen.tsx` (`Threads`, `Searching thread messages…`, etc.)
  - `apps/mobile/src/features/connection/ConnectionEnvironmentRow.tsx` (`Label`, `URL`, `Save`, `Reconnect environment`, `Remove environment`, etc.)
  - `apps/mobile/src/state/use-remote-environment-registry.ts` (`Remove from this device?`, `Cancel`, `Remove`, forget-device prompt)
  - `apps/mobile/src/features/settings/SettingsRouteScreen.tsx` (`Hub devices`, `Could not open guide`, `Try opening the Tailscale guide again.`)
  - `apps/mobile/src/features/library/hostMemoryClient.ts` + `HostMemoryBrowser.tsx` (local error codes mapped to translated UI strings in `HostMemoryBrowser` while preserving arbitrary host error messages)
  - `apps/mobile/src/features/pull-requests/PullRequestListFilters.tsx` & `PullRequestInlineCommentScreen.tsx`
  - `apps/mobile/src/components/ComposerContextSheet.tsx`, `FilePreview.tsx`, `VideoPreviewModal.tsx`

## Plan

### Scope & Collision Boundaries
- **Strictly excluded (parallel lanes):** mobile browser live-view components (`P3-18`, e.g. `apps/mobile/src/features/preview/*`, `LiveView*`, `BrowserPreview*`), `packages/goat2-client/**`, and `packages/v1/client-runtime/src/goat2/**` (`subagents`/`outbox`).
- **Clean-room:** no external product names, comparisons, or local paths in code, comments, tests, or devlogs.
- **Local Mac rule:** no Xcode full builds; verify via `pnpm --filter @goat/mobile typecheck`, mobile unit/react tests, `sh apps/mobile/modules/goat-pen/tests/swift/run.sh`, `pnpm check:i18n`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`, `python3 scripts/check-layers.py --manifests`, `pnpm --filter @goat/mobile generate -- --check`, and `pnpm install --frozen-lockfile`.

### Slice 1: Remove `@clerk/expo`, `@clerk/expo-native-components`, `expo-auth-session`, and Clerk-only dead UI
1. Delete dead Clerk-only UI/config files:
   - `apps/mobile/src/features/cloud/AccountDeletionSection.tsx` & `AccountDeletionSection.test.tsx`
   - `apps/mobile/src/features/cloud/GoatConnectProfilePage.tsx`
   - `apps/mobile/src/features/cloud/RestoreConnectAccessButton.tsx`
   - `apps/mobile/src/features/cloud/ConnectOnboardingRouteScreen.tsx`
   - `apps/mobile/src/features/cloud/connectOnboardingNavigation.ts`
   - `apps/mobile/src/features/settings/SettingsAuthRouteScreen.tsx`
   - `apps/mobile/src/features/connection/CloudEnvironmentRows.tsx`
   - `apps/mobile/clerk-theme.json`
   - `patches/@clerk__expo-native-components@0.4.0.patch`
2. Simplify live mobile files so zero files import `@clerk/*`:
   - `apps/mobile/src/features/cloud/cloudAccountService.ts`: replace `@clerk/expo` type import with structural `CloudAuthClient` interface.
   - `apps/mobile/src/features/cloud/CloudAuthProvider.tsx`: drop `@clerk/expo` and `@clerk/expo/token-cache`, preserve startup teardown (`releaseAgentAwarenessRelayTokenProvider()` + `setManagedRelaySession(appAtomRegistry, null)`), keep `installCloudAccountService()` returning `() => {}`, and update `CloudAuthProvider.disabled.test.tsx` and `CloudAuthProvider.test.ts` (keep account isolation & lifecycle tests, remove ClerkProvider mock assertions).
   - `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` & test: remove `useAuth`, `SignedOutPairingNotes`, and `GoatConnectSection`; always render `NoAccountPairingNotes`.
   - `apps/mobile/src/features/settings/SettingsRouteScreen.tsx` & test: remove `useAuth`/`useUser` and `ConfiguredSettingsRouteScreen`; always render `LocalSettingsRouteScreen`.
   - `apps/mobile/src/features/settings/SettingsNotificationsRouteScreen.tsx` & test: remove `useAuth` and dead `ConfiguredSettingsNotificationsRouteScreen`; keep local notifications screen (`GoatBotLocalNotificationsSettings`).
   - `apps/mobile/src/features/settings/SettingsEnvironmentsRouteScreen.tsx` & test: drop `CloudEnvironmentRows` render and `SHOWCASE_AVAILABLE_CLOUD_ENVIRONMENTS` usage (and remove dead export if unused).
   - `apps/mobile/src/Stack.tsx`, `apps/mobile/src/features/settings/settings-navigation.ts`, `apps/mobile/src/features/layout/workspace-overlay-routes.ts`, `apps/mobile/src/state/use-remote-environment-registry.ts`, and affected navigation tests: remove `SettingsAuth`, `SettingsWaitlist`, and `ConnectOnboarding` routes and navigation targets while keeping `appLinking.ts`'s `CLOUD_ONLY_LINK_PATH` rejection guard intact.
   - `apps/mobile/scripts/generate-uniwind-themes.mts`: remove `GENERATED_CLERK_THEME_PATH`, `clerkColorsFor`, and `clerkVariablesFor`, then regenerate `apps/mobile/generated-uniwind-themes.css` and verify `--check`.
   - `apps/mobile/vite.config.ts`: drop deleted `AccountDeletionSection.test.tsx` from the explicit react-project test list.
3. Manifest & lockfile cleanup:
   - Remove `@clerk/expo`, `@clerk/expo-native-components`, and `expo-auth-session` from `apps/mobile/package.json`.
   - Remove `@clerk/expo` from `pnpm-workspace.yaml` catalog, and remove `@clerk/expo-native-components` and `expo-auth-session` from `overrides` / `patchedDependencies`.
   - Run `pnpm install` (after `scripts/disk-preflight.sh`) to regenerate `pnpm-lock.yaml`, then verify `pnpm install --frozen-lockfile`.
   - Update `docs/structure/40_deps.md` to drop the `@clerk/expo` mention (and deduplicate the repeated `apps/mobile` bullet if appropriate).

### Slice 2: Remove `apps/mobile/modules/goat-websocket`
1. Delete `apps/mobile/modules/goat-websocket/` (all 4 files), `apps/mobile/src/lib/webSocketConstructor.ios.ts`, and `apps/mobile/src/lib/webSocketConstructor.ios.test.ts`.
2. Keep `apps/mobile/src/lib/webSocketConstructor.ts` (`Socket.layerWebSocketConstructorGlobal`) and `apps/mobile/src/lib/runtime.ts` unchanged so iOS/Android/web all resolve the same global WebSocket layer for `@goat/client-runtime`.
3. Update `apps/mobile/modules/goat-pen/tests/swift/run.sh` (drop the `cmp` check against `goat-websocket`) and `apps/mobile/modules/goat-pen/ios/InboundBatcher.swift:9` comment. Run `sh apps/mobile/modules/goat-pen/tests/swift/run.sh` to verify Swift tests stay green.
4. Remove the `apps/mobile/modules/goat-websocket/` row from `docs/PROVENANCE.md` (preserve `CREDITS.md`).

### Slice 3: Mobile i18n `H1` Cleanup, 9-Locale Catalog Sync & AST Gate
1. Upgrade `apps/mobile/src/i18n/catalogs.test.ts`:
   - Parse `apps/mobile/src/**/*.ts(x)` via the TypeScript AST (`typescript`) to extract all calls to `gt` or any local variable initialized from `useGT()`/`useSafeGT()` (or typed `SafeGTFn`), supporting double-quoted, single-quoted, and no-substitution template literals and `$context` at any property position in the options object.
   - Retain all existing invariants (hash key presence in `en.json`, exact key parity across all 9 locales, placeholder parity including ICU syntax awareness, Korean terminology rules) and add unit fixtures for the AST extractor.
2. Wrap confirmed hardcoded English strings with `gt(...)` (via `useSafeGT()` / `useGT()` as appropriate for each module) across the audited live non-preview surfaces:
   - `apps/mobile/src/features/threads/thread-list-v2-items.tsx`
   - `apps/mobile/src/features/threads/ThreadGitControls.tsx`
   - `apps/mobile/src/features/goat-bot/MobileBotRosterPanel.tsx`
   - `apps/mobile/src/features/goat-bot/useMobileThreadFollowMenu.tsx`
   - `apps/mobile/src/features/home/HomeScreen.tsx`
   - `apps/mobile/src/features/connection/ConnectionEnvironmentRow.tsx`
   - `apps/mobile/src/state/use-remote-environment-registry.ts`
   - `apps/mobile/src/features/settings/SettingsRouteScreen.tsx`
   - `apps/mobile/src/features/library/hostMemoryClient.ts` & `HostMemoryBrowser.tsx` (structured error kind/code translated in UI)
   - `apps/mobile/src/features/pull-requests/PullRequestListFilters.tsx` & `PullRequestInlineCommentScreen.tsx`
   - `apps/mobile/src/components/ComposerContextSheet.tsx`, `FilePreview.tsx`, `VideoPreviewModal.tsx`
3. Synchronize all 9 catalogs in `apps/mobile/src/i18n/translations/{en,es,zh,pt-BR,fr,de,ja,ko,ru}.json`:
   - Add exact GT-hashed entries (`generaltranslation/id` `hashSource`) for every newly wrapped string across all 9 languages, reusing verified translations from existing web/mobile catalogs where identical and preserving brand/technical tokens.
   - Prune provably dead catalog entries that existed solely in deleted Clerk-only screens.
4. Add regression tests:
   - AST extractor & catalog contract tests in `apps/mobile/src/i18n/catalogs.test.ts` (including loop shadowing, aliased hooks, typed `SafeGTFn` parameters, dynamic option rejection, and ICU placeholder extraction).
   - Korean & Japanese error-translation regression test in `apps/mobile/src/features/library/HostMemoryBrowser.test.tsx` (proving typed `HostMemoryLocalError` localizes in `ko`/`ja` while arbitrary host error messages stay verbatim).

## Decisions

- Keep `cloudAccountService.ts` (decoupled from `@clerk/expo` via a structural interface) plus `dpop.ts`, `managedRelayLayer.ts`, `publicConfig.ts`, and `mobile-preferences.ts` schema fields so non-Clerk runtime layers, persisted user preferences, and `keptSummaryPersistence` tests stay intact without unnecessary churn.
- Keep `webSocketConstructor.ts` (`Socket.layerWebSocketConstructorGlobal`) so `apps/mobile/src/lib/runtime.ts` and `@goat/client-runtime` continue compiling and functioning for any non-Pen WebSocket path while dropping the native iOS `goat-websocket` pod.
- Keep `appLinking.ts` rejecting `connect-onboarding`, `settings/auth`, and `settings/waitlist` when cloud config is disabled so stale external links continue failing closed.
- Exclude `apps/mobile/src/features/preview/` (`P3-18`), `packages/goat2-client/**`, and `packages/v1/client-runtime/src/goat2/**` completely to avoid collisions with parallel lanes.

## Plan Audit (Terra `gpt-6.1-terra` xhigh)

Verdict: **PASS-WITH-CHANGES** (0 P0/P1). Folded in before and during Phase B:

- **Base drift:** Fetched latest `origin/goat2` (`806ad517298`) and created branch `goat2_r3_mobile_cleanup_i18n` directly on `806ad517298`.
- **P2 (`generate-uniwind-themes.test.ts`):** Updated `apps/mobile/scripts/generate-uniwind-themes.test.ts:42-63` to retain full cross-theme variable parity while asserting zero `--color-clerk-*` variables remain.
- **P2 (`goat-websocket` non-Pen reachability & autolinking):** Documented that `packages/v1/client-runtime/src/rpc/session.ts:211` and `outdatedHostUpdate.ts:83` still read `Socket.WebSocketConstructor` for legacy non-Pen v1 paths; `apps/mobile/src/lib/webSocketConstructor.ts` (`Socket.layerWebSocketConstructorGlobal`) continues to satisfy that contract on iOS/Android/web, trading only v1 `permessage-deflate` compression on iOS (`docs/lanes/PART9.md:60`). Verified Expo `expo-modules-autolinking search` on both iOS and Android reports `goat-websocket: false`, `clerk: false`, `auth-session: false`, `goat-pen: true`. Native Xcode/Gradle builds remain listed under `NOT RUN:`.
- **P2 (AST scanner & ICU parser):** Implemented `apps/mobile/src/i18n/catalogScanner.test-support.ts` (Babel TS/JSX AST, test-only helper never bundled into RN) supporting aliased hooks (`useGT`/`useSafeGT`), typed `SafeGTFn`/`ReturnType<typeof useGT>` parameters (including destructured object params), fallback bindings (`props.gt ?? fallbackTranslate`), lexical scope shadowing, non-first `$context`, explicit rejection of dynamic sources/dynamic `$context`/spread/non-object options (caught and fixed `WorkspaceConnectionTitle.tsx:45`), plus a real ICU MessageFormat placeholder parser handling `plural`/`selectordinal`/`select` nested placeholders and quoted literals, with unit fixtures in `apps/mobile/src/i18n/catalogs.test.ts`.
- **P2 (Obsolete route tests):** Migrated `workspace-tab-navigation.test.ts` and `workspace-stack-projection.test.ts` to live modal/overlay routes (`SettingsLegal`, `ConnectionsNew`) while preserving `appLinking.test.ts` rejection/counterexample coverage.
- **P3s:** Kept English fallback behavior via `useSafeGT()`, localized `use-remote-environment-registry.ts` at hook top level with `gt` in callback deps, classified local memory errors via `HostMemoryLocalError` in `hostMemoryClient.ts` while preserving arbitrary host errors verbatim, and preserved historical provenance rows (`docs/PROVENANCE.md:3081`, `apps/mobile/modules/goat-pen/README.md:7`, `CREDITS.md`).

## Build (2026-12-08)

- **Slice 1 (Clerk & Connect dead UI/deps):** Removed `@clerk/expo`, `@clerk/expo-native-components`, and `expo-auth-session` from `apps/mobile/package.json`, `pnpm-workspace.yaml`, `patches/@clerk__expo-native-components@0.4.0.patch`, and regenerated `pnpm-lock.yaml` (-615 lines, 0 `@clerk`/`expo-auth-session` matches). Deleted 11 dead Clerk UI/theme files, decoupled `cloudAccountService.ts` via structural `CloudAuthClient`, preserved `CloudAuthProvider.tsx` startup relay-session teardown, removed `SettingsAuth`/`SettingsWaitlist`/`ConnectOnboarding` routes from `Stack.tsx`, and regenerated `apps/mobile/generated-uniwind-themes.css`.
- **Slice 2 (`goat-websocket`):** Deleted `apps/mobile/modules/goat-websocket/` (4 files), `apps/mobile/src/lib/webSocketConstructor.ios.ts`, and `webSocketConstructor.ios.test.ts`; updated `apps/mobile/modules/goat-pen/tests/swift/run.sh`, `InboundBatcher.swift` comment, and `docs/PROVENANCE.md`.
- **Slice 3 (Mobile i18n `H1`):** Localized 12 live non-preview mobile files (`thread-list-v2-items.tsx`, `ThreadGitControls.tsx`, `MobileBotRosterPanel.tsx`, `useMobileThreadFollowMenu.tsx`, `HomeScreen.tsx`, `ConnectionEnvironmentRow.tsx`, `use-remote-environment-registry.ts`, `SettingsRouteScreen.tsx`, `hostMemoryClient.ts` + `HostMemoryBrowser.tsx`, `PullRequestListFilters.tsx`, `PullRequestInlineCommentScreen.tsx`, `ComposerContextSheet.tsx`, `FilePreview.tsx`, `VideoPreviewModal.tsx`) plus fixed `WorkspaceConnectionTitle.tsx:45` options object. Synced all 9 mobile locale catalogs (+166 new entries, -61 provably dead Clerk-only entries; 2,378 keys per locale). Added AST/ICU unit fixtures in `catalogs.test.ts` and `ko`/`ja` local-error + raw-host-error regression tests in `HostMemoryBrowser.test.tsx`.

## Code Review (Terra `gpt-6.1-terra` xhigh)

Round 1 on `bb6fff74e7b`: **APPROVE** (0 P0/P1). All P2/P3 follow-ups folded in before push:

- **P2 (`FilePreview.tsx`):** Wrapped fallback document name lookup in `useEffectEvent(() => name ?? gt("Document"))` so `gt` is not in the viewer-open `useEffect` dependency list and `SafeGTBridge` re-renders never abort and relaunch an open document viewer.
- **P2 (`catalogScanner.test-support.ts`):** Added `ForStatement`, `ForInStatement`, and `ForOfStatement` lexical-scope handling so loop-bound translators (`for (const t = useSafeGT(); ...)`) are tracked and loop-shadowed identifiers (`for (const gt of callbacks) gt(42)`) are not misclassified as translator calls; added unit fixtures in `catalogs.test.ts`.
- **P3 (`HomeScreen.tsx:798-806` & devlog):** Wrapped `"Change hub"` and `"Scan QR code"` in `gt(...)` (already present in all 9 catalogs) and aligned the devlog test summary with the exact regression tests added.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_mobile_cleanup_i18n` | R3-MOBILE-CLEANUP | Legacy dep removal + mobile i18n H1 | base `806ad517298` (2026-12-08) |

## Verification Proofs

Observed on `goat2_r3_mobile_cleanup_i18n` (base `origin/goat2` `806ad517298`, 2026-12-08):

- `pnpm --filter @goat/mobile typecheck` (`tsc --noEmit`): exit 0.
- `pnpm --filter @goat/mobile test` (`vp test run --project unit --project react`): **799/799 test files passed**, **7,767 passed**, 1 skipped, 0 failed (includes React Compiler checks across modified mobile screens).
- `pnpm --filter @goat/mobile exec vp test run --project unit src/i18n/catalogs.test.ts src/features/library/HostMemoryBrowser.test.tsx src/features/settings/SettingsRouteScreen.test.tsx` (re-run after preserving JSON catalog key order): **3/3 files, 16/16 tests passed**.
- `sh apps/mobile/modules/goat-pen/tests/swift/run.sh`: `ok` (exit 0).
- `pnpm --filter @goat/mobile generate -- --check`: exit 0.
- `pnpm --filter @goat/mobile config:prod`: exit 0.
- `expo-modules-autolinking search --json --platform ios` & `--platform android`: 54 modules on both platforms; `goat-websocket: false`, `clerk: false`, `auth-session: false`, `goat-pen: true`.
- `pnpm install --frozen-lockfile`: exit 0; `rg -n "@clerk|expo-auth-session" pnpm-lock.yaml`: 0 matches.
- `pnpm check:i18n`: 9 languages, 7,718 keys, 0 missing, 0 problems, 0 new/stale hardcoded web entries.
- `pnpm check:ratchets`: all ratchets PASS (8,329 source files scanned, `mcp-catalog-codegen` in sync).
- `python3 scripts/check-layers.py --manifests`: `ok, 49 crates, 0 without a layer, 0 layer violations`.
- `python3 -B scripts/v1-lift.py --check`: `1443 lifted, 225 bridges, 56 externals, 0 problems`.
- `node scripts/check-discipline.ts`: run on committed head (see below).
- `NOT RUN:` Xcode iOS full build, Android Gradle build, iOS Simulator / Android Emulator / physical device run (prohibited on this local Mac per lane rules; static autolinking, Expo config, Swift `InboundBatcher`/`PenLANDiscovery` tests, TS typecheck, and full 799-file unit+react suite ran locally).

## Open Gaps

- Remaining heuristic hardcoded English candidates across lifted v1 mobile files outside the high-impact `H1` wave above remain tracked for follow-up sweeps once the AST extractor and initial wave land.
