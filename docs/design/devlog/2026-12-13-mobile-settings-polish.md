# Mobile Settings Full Audit & `$dev-design` Polish (Zero Raw Text + Motion)

## Goal

Audit and polish all Mobile Settings screens under `apps/mobile/src/features/settings/**` with
`$dev-design` and `DESIGN.md` §10.2 parity:

1. **Zero raw text**: eliminate hardcoded English UI strings missing `useSafeGT` / `useGT`, raw
   enum/slug values (e.g. `requiredProfile`, raw `environmentId` fallbacks), raw technical error
   dumps, and bare-text loading/empty states across every Mobile Settings screen and helper, with
   complete 9-locale coverage (`en, ko, ja, zh, de, es, fr, pt-BR, ru`) and natural Korean copy
   (`프로바이더`, `분기`, zero em-dashes).
2. **Unified grouped settings visual hierarchy**: consistent `<SettingsScreen>` shell, uniform
   rounded inset grouped cards (`SettingsSection`), unified `AppText` typography (`>= 12px` floor,
   `400/500/600` weights), `44pt+` thumb-friendly touch targets, neutral monochrome ink controls
   (`FE-COLOR-RESTRAINT-01`, chromatic hue only for danger/status), zero one-sided accent bars
   (`FE-SIDE-ACCENT-01`), and `UX-STATE-01` loading skeletons / empty CTAs / recoverable errors.
3. **UI-thread Reanimated micro-motion**: restrained, `useReducedMotion()`-aware UI-thread section
   entrance and collapsible disclosure transitions (`SettingsMotion.tsx`) with zero JS-thread jank,
   zero React Compiler bailouts, and zero startup module graph leaks.
4. **Preserve all functionality**: keep every existing host contract, write guard, and PR `#5937`
   Mobile Memory & Dreaming toggles and provider consent revocation 100% intact.

## Work Classification

**C3** (broad cross-screen UI and i18n surface across `apps/mobile/src/features/settings/**` and
all 9 mobile translation catalogs; zero Rust/host/contract changes, strict disjoint ownership).

## Phase P Audit Evidence

Baseline `origin/goat2` `12d3a8cefa0` (2026-12-13). Inventory: 151 non-test source files under
`apps/mobile/src/features/settings/**`.

### 1. Hardcoded English / Missing i18n (`useSafeGT` / `useGT`)

AST scan found 32+ TSX/TS modules with hardcoded UI text outside `gt(...)` (115+ direct JSX/attribute
hits plus ~200+ expression/object/helper literals):

- **Core routes & headers**:
  - `apps/mobile/src/features/settings/SettingsAboutRouteScreen.tsx:31,99-108,131,170`: hardcoded
    `title="About GOAT 2"`, `title="App"`, update statuses (`"Checking…"`, `"Downloading…"`,
    `"Update ready"`, `"Restarting…"`, `"Up to date"`), and raw URL body in beta alert.
  - `apps/mobile/src/features/settings/ScheduledTaskPickerScreens.tsx:18-19,133,146`: hardcoded
    `"Scheduled task"`, `"Open a scheduled task form first."`, `"Base branch"`,
    `"This project is no longer available."`.
  - `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:52,57,63`:
    hardcoded `"Filter settings environments and projects"`, `"Settings scope"`, `"All environments"`.
  - `apps/mobile/src/features/settings/components/SettingsLegalDocumentRouteScreen.tsx:82,91,104,156,161`
    and `SettingsLegalDocumentHeaderButtons.tsx:14,29`: hardcoded `"Couldn't load the"`, `"Try Again"`,
    `"Open in Browser"`, `"The page could not be loaded."`, status template, accessibility labels.
- **Memory & Dreaming (keep PR #5937 controls & consent intact)**:
  - `apps/mobile/src/features/settings/MemoryV2Screen.tsx:238-265,352-362,393-415`: hardcoded English
    group labels (`FILE_GROUP_LABELS`), dream stage labels (`DREAM_STAGE_ORDER`), history filters
    (`HISTORY_FILTERS`), tabs (`TAB_OPTIONS`), retention labels (`RETENTION_OPTIONS`), semantic state
    labels (`formatSemanticStateLabel`), and default prompt slot labels/reasons.
  - `apps/mobile/src/features/settings/MemorySyncDiagnostics.tsx:58,90,96-104,110,118,121,127,147-148`:
    zero i18n across all sync diagnostic headings, hold reasons, and action rows.
  - `apps/mobile/src/features/settings/MemoryMoveControl.tsx:53,62,91,119-120,131`,
    `MemoryProjectPicker.tsx:55-56,67,84,90,96`, `MemoryImportSettings.tsx:425`,
    `memoryScreenParts.tsx:12`, `useMemoryEditSession.ts:34,167,170`: hardcoded strings.
- **Providers, Connections, Machines & Updates**:
  - `apps/mobile/src/features/settings/ClaudeAccountControls.tsx:66,92,108,116,127,133,143,156` and
    `claude-account-plan.ts:19,21`: zero i18n.
  - `apps/mobile/src/features/settings/CodexHomeRouteStatus.tsx:115,241,274,324,335,341,365`:
    zero i18n, uses raw `Alert.alert`.
  - `apps/mobile/src/features/settings/EnvironmentRoutesSection.tsx:121-126,140,153,163,226,326,329`:
    zero i18n for section title, permissions copy, route status badges (`"In use"`, `"Sign-in refused"`).
  - `apps/mobile/src/features/settings/OutdatedServerUpdateSection.tsx:58,66-71,86-120` and
    `environmentUpdateCheck.ts:15`: zero i18n across update status, prompts, and actions.
  - `apps/mobile/src/features/settings/HubAccessNotice.tsx:54`, `HubChildSetup.tsx:25,59,72,80`,
    `provider-accounts-selection.ts:81-84`.
- **Bots, Channels & Backup Models**:
  - `apps/mobile/src/features/settings/MobileBackupModelsSection.tsx:56,74-82,91-136`: zero i18n,
    raw `Alert.alert`, raw RN `Text`.
  - `apps/mobile/src/features/settings/mobileBotChannels.ts:60-85`,
    `mobileSlackChannel.ts:103-115`, `MobileBotChannelsParts.tsx:237`, `MobileSlackParts.tsx:116,238`,
    `useMobileBotChannels.ts:62,68,137,257`, `useMobileSlackChannel.ts:44,48`.
- **Computer Use, Server Controls, Projects & Scheduled Tasks**:
  - `apps/mobile/src/features/settings/computerUse/ComputerUseReadiness.tsx:16-30,43-54,93-98,117,132,151`,
    `AllowedApps.tsx:17-26`, `ComputerUseAdvancedRow.tsx:32`: zero i18n.
  - `apps/mobile/src/features/settings/AgentWorkspaceTerminalSettings.tsx:54-56,106,111`,
    `TelemetryConsentSection.tsx:22-32`, `ProjectActionsSettings.tsx:91,134-146,180,197,219,229`.
  - `apps/mobile/src/features/settings/components/AutoSettleDaysField.tsx:19`,
    `BlockedBrowserHostsSettings.tsx:24-25,44-45,52-69`, `BranchNamingSettings.tsx:10-12,56-98`,
    `DatabaseStorageNotice.tsx:33-48`, `ScheduledTaskPromptField.tsx:30-42`,
    `SettingsDragHandle.tsx:36-39`, `SettingsProjectOverridesSection.tsx:16-32`,
    `StandingInstructionsSettings.tsx:18-39`.
  - `apps/mobile/src/features/settings/ScheduledTaskNotificationPolicySection.tsx:6-8,26,43,48`,
    `scheduledTaskPresentation.ts` (29 presentation strings), `useSettingsWriter.ts:38`.

### 2. Raw Enums / Slugs / Technical Error Strings

- `apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:151`: renders raw
  `{item.requiredProfile}` slug (e.g. `"owner"`, `"worker"`) directly in the metadata line.
- `apps/mobile/src/features/settings/SettingsClientStorageRouteScreen.tsx:51,116`: falls back to raw
  `environment.environmentId` UUID/slug when machine label is missing.
- Raw error message passthrough without user-safe sanitization:
  - `apps/mobile/src/features/settings/SettingsAccountRouteScreen.tsx:93,139,169`
  - `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:213,278`
  - `apps/mobile/src/features/settings/MobileBotChannelsByobParts.tsx:17`
  - `apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:266`
  - `apps/mobile/src/features/settings/OutdatedServerUpdateSection.tsx:58,106`
  - `apps/mobile/src/features/settings/useMobileBotChannels.ts:257`

### 3. Bare Loading / Empty / Error States (`UX-STATE-01`)

- `apps/mobile/src/features/settings/SettingsAccountRouteScreen.tsx:196-227`: `!primaryEnv` empty
  card lacks a primary CTA ("Pair a machine"); loading state is a bare spinner row instead of a
  structured profile skeleton; error `Retry` pressable (`px-3 py-2`) is `< 44pt`.
- `apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:116-138`: bare text
  `"Loading decisions…"`, bare text empty state without clear explanation, unframed error text.
- `apps/mobile/src/features/settings/SettingsScheduledTasksRouteScreen.tsx:1122`: bare
  `<Text className="p-4 ...">{gt("Loading tasks…")}</Text>`.
- `apps/mobile/src/features/settings/MemoryV2Screen.tsx:1108`: bare
  `<Text>{gt("Loading file…")}</Text>`.
- `apps/mobile/src/features/settings/computerUse/ComputerUseReadiness.tsx:133-137`: error text
  rendered unpadded directly inside `<SettingsSection>`.
- `apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:90-97,180-184`: bare
  unframed `<Text>` for empty / missing environment states without a card or pairing CTA.

### 4. Visual Hierarchy, Layout, Typography & Touch Targets

- **Shell inconsistency**: `SettingsFollowUpRouteScreen.tsx:48-63` and
  `SettingsKeyboardRouteScreen.tsx:52-67` bypass `SettingsScreen`, hand-rolling
  `AndroidScreenHeader` + `NativeStackScreenOptions` + `View bg-sheet`, missing
  `SettingsScreenContent` and bottom-inset handling; `SettingsAccountRouteScreen.tsx:192` and
  `SettingsAccountDeleteRouteScreen.tsx:176` override `bg-screen` on `ScrollView` inside
  `SettingsScreen`'s `bg-sheet`.
- **Ad-hoc row / typography mismatches**:
  - `SettingsAboutRouteScreen.tsx:111-128`: custom `versionRow` with `text-lg` + `gap-4` +
    `text-foreground-muted/70` instead of `ListRowLayout` (`textRole="body"`, `min-h-14`).
  - `SettingsFollowUpRouteScreen.tsx:77`, `SettingsKeyboardRouteScreen.tsx:81`,
    `ToolCallVisibilitySection.tsx:47`, `MobileBackupModelsSection.tsx:130`: explanatory copy placed
    outside `<SettingsSection footer={...}>` with inconsistent padding.
- **Raw React Native `Text` instead of `AppText`** (11 files): `HostNotificationSettingsSection.tsx`,
  `HostPromptSuggestionsSetting.tsx`, `MobileBackupModelsSection.tsx`,
  `MobileBotChannelsByobParts.tsx`, `MobileBotChannelsParts.tsx`, `MobileProactiveBotSection.tsx`,
  `MobileProjectTaskFolderSecretsCard.tsx`, `MobileSlackParts.tsx`, `MobileSlackToolOptIns.tsx`,
  `SettingsChannelsRouteScreen.tsx`, `SettingsGoatBotRouteScreen.tsx`.
- **Touch targets `< 44pt`**:
  - `SettingsAccountRouteScreen.tsx:222` (`Retry` pressable `px-3 py-2`)
  - `HostAppearanceBridge.tsx:66,74` (`Undo` / `Keep` pressables `px-3 py-1.5`)
- **Native `Alert.alert` instead of unified `Dialog`**: `CodexHomeRouteStatus.tsx`,
  `MobileBackupModelsSection.tsx`, `SettingsGoatBotRouteScreen.tsx`.
- **Motion gaps**: only 2 Settings files (`EnvironmentRoutesSection.tsx`,
  `SettingsMicrophoneRouteScreen.tsx`) use Reanimated; Settings sections and collapsible disclosures
  (`ComputerUseReadiness`, `MemorySyncDiagnostics`, `MobileBackupModelsSection`,
  `EnvironmentRoutesSection` permissions, `HubChildSetup`) pop in/out abruptly without smooth
  UI-thread motion.

## Architecture & Implementation Plan (Phase B: Revised After Dual A-Gate)

1. **Shared Settings Primitives (`apps/mobile/src/features/settings/components/`)**:
   - `SettingsSidebarContext.ts`: pure-React context module decoupled from `SettingsSection.tsx`
     (re-exported from `SettingsSection.tsx` for backwards compatibility) so `SettingsRow.tsx` and
     startup-loaded `SettingsMemoryEntryPoints.tsx` stay free of Reanimated imports.
   - `SettingsMotion.tsx`:
     - `SettingsDisclosure`: accessible `44pt+` (`min-h-14`) pressable disclosure header with
       `accessibilityState={{ expanded }}`, rotating `chevron.right` (`0deg -> 90deg`) via
       `useReducedMotion()` + `useAnimatedStyle` with destructured primitive `targetRotation` and
       `rotationDuration` (`withTiming(targetRotation, { duration: rotationDuration, reduceMotion:
       ReduceMotion.System })`, zero `.value` writes in render, zero `props` closure capture in
       Worklets, zero extra `useEffect`, zero React Compiler bailouts). Unmounts collapsed content so
       hidden controls are never read by VoiceOver, and fades mounted expanded content in cleanly
       (with guarded Reanimated builder helpers so partial test mocks never throw).
     - `SettingsSectionEntrance`: opt-in (`enabled?: boolean`, default `false`) fade-only entrance
       (no vertical translate bounce, honoring `DESIGN.md` `MOTION_INTENSITY: 2` /
       `DESIGN_VARIANCE: 3` and leaving cross-feature callers and LegendList rows undisturbed).
   - `SettingsStates.tsx` & `SettingsStatusPill.tsx`: `SettingsSkeletonSection` (grouped skeleton
     card matching `MOBILE_SHAPE.group`), `SettingsEmptySection` (`UX-STATE-01` empty state with
     optional CTA), `SettingsErrorNotice` (recoverable error with `44pt+` Retry button), and
     `SettingsStatusPill` (standalone neutral/emphasis/danger status pill).
   - `settingsErrorCopy.ts`: `formatSettingsError(error, fallback)` that preserves clean actionable
     host/domain sentences (including PR #5937 `"This computer refused the change."` and
     `ComputerUseReadiness` reasons) and replaces only raw JS/transport/malformed dumps
     (`TypeError:`, `SyntaxError:`, `JSON Parse`, `Unexpected token`, `ECONNREFUSED`, `ENOTFOUND`,
     `ETIMEDOUT`, `Network request failed`, `Malformed ... response from host`, HTML documents,
     stack traces, empty text). Composed with `redactBotChannelSecrets` on channel error paths.
2. **Screen & Component Polish**:
   - Migrate `SettingsFollowUpRouteScreen` & `SettingsKeyboardRouteScreen` to `SettingsScreen` +
     `SettingsSection footer={...}`; remove mismatched `bg-screen` on `SettingsAccountRouteScreen`
     and `SettingsAccountDeleteRouteScreen`.
   - Localize all 32+ non-localized/partially-localized settings files and presentation helpers
     strictly via static-literal `gt("...")` calls (positional `gt: SafeGTFn = fallbackTranslate`,
     whole ICU sentences, zero dynamic key lookups or spread options).
   - Localize closed-set enums and fallbacks (`requiredProfile` known profiles + `"Answer as: {profile}"`,
     `SettingsAccountDeleteRouteScreen` step/status, `MeshDevicesRevokeSection` platform/device fallback,
     `SettingsClientStorageRouteScreen` & `SettingsGoatBotRouteScreen` missing machine label fallback,
     `HubChildSetup` closed-set outcome/note copy, `MemoryV2Screen` helpers keeping PR #5937 intact).
   - Replace bare loading/empty/error states in `SettingsAccountRouteScreen`,
     `SettingsDecisionInboxRouteScreen`, `SettingsScheduledTasksRouteScreen`,
     `SettingsProviderAccountsRouteScreen`, `MemoryV2Screen`, and `ComputerUseReadiness`.
   - Wire `SettingsDisclosure` into `ComputerUseReadiness`, `MemorySyncDiagnostics`,
     `MobileBackupModelsSection`, and `EnvironmentRoutesSection` permissions (preserving tested
     Show/Hide labels and collapsed summary visibility), and wire opt-in `SettingsSectionEntrance`
     into `SettingsFollowUpRouteScreen` and `SettingsKeyboardRouteScreen`.
   - Replace raw RN `Text` with `AppText` across all 11 settings files; replace `font-goat-bold`
     with `font-goat-semibold` (`DESIGN.md:301`); raise all `< 44pt` touch targets (`min-h-11` /
     `hitSlop >= 12`); flatten nested bordered subcards in Account / ActiveWebSessions / MeshDevices;
     replace `Alert.alert` with `Dialog` in `CodexHomeRouteStatus`, `MobileBackupModelsSection`, and
     `SettingsGoatBotRouteScreen` (keeping `InterruptedMemoryUndoNotice` on `Alert.alert`).
3. **9-Locale i18n Catalogs (`apps/mobile/src/i18n/translations/*.json`)**:
   - Compute exact GT source hashes (`hashSource({ source, dataFormat: "ICU" })`) for every new
     `gt(...)` literal and add natural, idiomatic translations across all 9 locales
     (`en, ko, ja, zh, de, es, fr, pt-BR, ru`), strictly maintaining Korean terminology
     (`프로바이더`, `분기`), ICU placeholder parity, and zero em-dashes.
4. **Tests**:
   - Add focused tests covering `SettingsMotion`, `SettingsStates`, `formatSettingsError` (including
     negative tests proving PR #5937 host sentences and secret redaction survive), and expanded
     Korean / zero-raw-text settings coverage; update affected owned settings tests cleanly.
5. **Documented Out-of-Scope Boundaries**:
   - English strings emitted inside out-of-scope `@goat2/client-runtime` (`presentMemorySync`,
     `readinessSteps`) and out-of-scope callers (`OperationalRoutinesSection`, `SubagentRow`,
     `MobileBotChannelsRow`, `MobileBotChannelsRow` callers) stay English until their owning lanes
     pass `gt` or localize `client-runtime`.
   - Release Hermes iOS Simulator screenshot capture & `ci:*` labeling are owned by the coordinator
     (`thr_9e715430`) per lane brief (`authority.merge = false`, 0 `ci:*` labels on PR).

## Active Branches / SHAs

| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `goat/e9729379` | Polish-L6 | `apps/mobile/src/features/settings/**`, `apps/mobile/src/i18n/translations/*` | Base `12d3a8cefa0`, Phase B/C ready for Dual C-Gate |

## Reviews

### Dual A-Gate (Plan & Audit Review)
- **Gemini 4 Neon** (`thr_0d060605b35cbc6f320cba15f6484a9a`): 2 P0s, 5 P1s, 4 P2s.
  - P0-1 (Reanimated import graph & unmocked jsdom tests / `memoryNativeHarness.tsx`): resolved by
    extracting `SettingsSidebarContext.ts`, guarding Reanimated builders, and mocking `SettingsMotion`
    in owned tests.
  - P0-2 (`catalogs.test.ts` static literal scanner & ICU rules): resolved by using `switch` /
    inline literal `gt("...")` functions with positional `gt: SafeGTFn = fallbackTranslate`.
  - P1-1..P1-5 (opt-in motion, `AppText`/`Dialog` test mocks, exact test assertions, missed raw text
    / `<44pt` touch targets / `font-goat-bold`, PR #5937 invariants): all incorporated above.
- **Opus 5.5** (`thr_379448665367b9f321582a1f70419f3a`): Verdict "approve after changes" (0 P0, 8 P1, 7 P2).
  - P1-1 (no dynamic `gt` table lookups), P1-2 & P1-8 (out-of-scope `client-runtime` & callers
    documented), P1-3 (`formatSettingsError` must preserve host sentences and handle `Malformed ...`),
    P1-4 (compose with `redactBotChannelSecrets`), P1-5 (unmount collapsed disclosure content + keep
    summaries outside disclosure), P1-6 (drop default bounce entrance, fade-only opt-in + chevron
    state motion), P1-7 (document Release Hermes simulator proof handoff to coordinator): all resolved.

### Dual C-Gate (Final Implementation Review)
- **Opus 5.5** (`thr_7f2d93643448404dbc426efeb23b9e34`) on `3f24128d9a`: **PASS** (0 P0, 0 P1, 5 P2).
  - Addressed P2-1 (hoisted fallback strings out of `useEffect`/`useCallback` deps in `SettingsMemoryRouteScreen.tsx` & `MemorySyncDiagnostics.tsx`), P2-2 (passed `gt` to `failureMessage` & localized `useMobileBotChannels.ts`), P2-4 (moved `mobileSlackChannel.ts` import to top), and P2-5 (removed em-dashes from devlog).
- **Gemini 4 Neon** (`thr_57b65f0822cd4d7f93123684384ef5eb`) on `3f24128d9a`: **REQUEST CHANGES** (1 P0, 3 P1, 5 P2).
  - **P0-1 (Worklet closure capturing `props` in `SettingsDisclosure`)**: fixed by destructuring `targetRotation` and `rotationDuration` before `useAnimatedStyle`; verified with production `babel-preset-expo` (`__closure=[withTiming,targetRotation,rotationDuration,ReduceMotion]`).
  - **P1-1 (`useMobileBotChannels.ts` & `useMobileSlackChannel.ts` unlocalized strings / missing `gt` forwarding / raw `environmentId` slice)**: fixed by calling `useSafeGT()`, forwarding `gt` to `parseBotChannelOAuthCallback`, using `gt("Saved machine")`, and adding the 4 new keys across all 9 locales (4140 keys each).
  - **P1-2 (`ActiveWebSessionsSection.tsx` `Revoke all` sub-44pt target)**: raised to `min-h-11` (`44pt+`).
  - **P1-3 (dead exports `SettingsInfoRow` & unwired `SettingsSectionEntrance` default)**: removed unused `SettingsInfoRow`, made `SettingsSectionEntrance` strictly opt-in (`!props.enabled`), and wired it into `SettingsFollowUpRouteScreen` and `SettingsKeyboardRouteScreen`.
  - **P2-1 & P2-2**: resolved alongside Opus P2-1 and updated devlog wiring notes above.

## Verification Proofs

- `pnpm --filter @goat/mobile test`: PASS (1082/1082 test files, 10045 passed, 1 skipped, 0 failed; includes `reactCompilerCoverage` 1979/1979, `colorClassCoverage` 7/7, `startupModuleGraph` 37/37, `hermesRuntimeSafety` 5/5, `i18n/catalogs.test.ts` 9/9, `SettingsPolish.test.tsx` 8/8, and all 71 settings test files including PR #5937 `SettingsMemoryRouteScreen.memorySettings.test.tsx`).
- Production Babel worklet closure verification (`babel-preset-expo`, `envName: "production"` on `SettingsMotion.tsx`): PASS (`__closure=[withTiming,targetRotation,rotationDuration,ReduceMotion]`, zero `props` capture).
- `pnpm -r typecheck`: PASS (exit 0 across all workspace packages and apps).
- `pnpm lint:oxlint`: PASS (0 warnings, 0 errors on 12311 files).
- `pnpm check:i18n`: PASS (0 missing keys, 0 problems).
- `pnpm check:ratchets`: PASS (all ratchets pass; `ts-orphan-exports-and-stubs: 218 / 219`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings).
- `NOT RUN:` Release Hermes iOS Simulator boot + Light/Dark paired screenshot capture (`scripts/mobile-paired-e2e.ts` / `pr-evidence-upload.sh`) and `ci:mobile` label: handed off to coordinator (`thr_9e715430`) per Polish-L6 brief (`authority.merge = false`, 0 `ci:*` labels on PR, avoiding concurrent contention on shared `GOAT Dev iPhone`).
