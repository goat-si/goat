# 2026-12-13 — Web & Desktop Settings Full Audit & `$dev-design` Polish (Polish-L5)

- **Base commit:** `12d3a8cefa` (`origin/goat2`)
- **Work class:** `C3` (shared Settings chrome/shell/CSS, multiple Settings pages across all 5 groups / 15 pages, 9-locale `settings` i18n shards; 0 Rust lines, 0 wire/RPC schema changes)
- **Strict owned scope:**
  - `apps/web/src/settings/**`
  - `apps/web/src/components/settings/**`
  - `apps/web/src/*Settings*.tsx`, `apps/web/src/DiskUsageSection.tsx`, `apps/web/src/WorktreeSettingsSection.tsx`, `apps/web/src/StorageMeasurementRow.tsx`, `apps/web/src/SystemNotificationsRow.tsx`, `apps/web/src/ThemeImportRow.tsx`, `apps/web/src/ThemeSearchRow.tsx`, `apps/web/src/McpOAuthRow.tsx`
  - `apps/web/src/i18n/translations/*` (strictly `settings.*` namespace across all 9 locales: `en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`)
  - `docs/design/devlog/2026-12-13-web-settings-polish.md`
- **Out-of-scope (do not touch):** `apps/web/src/providers/*`, `apps/web/src/popup/**`, `apps/web/src/components/ui/*`, `apps/web/src/media-gen/**`, `apps/web/src/slot-features/**`, `apps/web/src/timeline/rowVisibility*`, `apps/mobile/`, `crates/`.

---

## Phase P — Full Settings Screen Audit Findings

Baseline checks on `12d3a8cefa`:
- `scripts/disk-preflight.sh`: PASS (kache 2.4.0 healthy)
- `pnpm check:ratchets`: PASS (note: `web-components-dir-files = 711/711`, `react-effect-hooks-justified = 395/395` — do not add new files under `apps/web/src/components/` or new `useEffect` hooks)
- `pnpm check:i18n`: PASS (9 locales, 10,842 keys, 0 missing)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- Global hygiene clean checks: `0` side-accent bar (`FE-SIDE-ACCENT-01`) violations; `0` bold (`700+`) font-weight violations.

### 1. Shared Chrome, Transitions, Focus & Interactive Tactility
- **No GPU-composited route/tab crossfade:** `apps/web/src/settings/SettingsRouteContent.tsx:278-518`, `GeneralSettingsPage.tsx:157-223`, `MemoryStorageSettingsPage.tsx:77-89`, `SecuritySystemSettingsPage.tsx:192-240`, and `ControlSettingsPage.tsx:146-158` swap pages/tabs abruptly with zero opacity/translateY crossfade.
- **Missing `:focus-visible` & `:hover` feedback across Settings controls:**
  - `apps/web/src/settings/SettingsPageShell.tsx:66-85, 95-151, 153-212` (`SettingsSubpageBackButton`, `SettingsSegmentTabs`, `SettingsDrilldownRow` with `all: "unset"`) lack `:hover`, `:active`, and `:focus-visible` rules in `settingsChrome.css`.
  - `apps/web/src/settings/BotsChannelsSettingsPage.tsx:179, 237`, `ChannelsSettingsPage.tsx:499`, `DevicesSection.tsx:32, 135-136, 351-358, 367-370, 392, 406, 425`, `ComputerUseAllowedAppsCard.tsx:303`, `ComputerUsePlatformReadinessCard.tsx:380, 665`, `bot/BotPicker.tsx:19, 51`, and `bot/ui.tsx:53` strip focus outlines without a shared `[data-settings-page]` focus-visible ring.
  - `apps/web/src/settings/SettingsNav.tsx:584-627`: search results lack query-match highlighting; return-dismiss and clear buttons lack hover/focus polish.
  - `apps/web/src/settings/projects/styles.tsx:65-76`: `SELECT_STYLE` applies `appearance: "none"` with `padding: "5px 28px 5px 10px"` but omits a chevron indicator, leaving native `<select>` elements looking like blank rectangles.
  - `apps/web/src/components/settings/FoldedSettingsSection.tsx:47, 74`: disclosure triggers lack calm hover surface feedback and smooth open/close disclosure polish.
- **Inconsistent canvas tokens & nested scroll containers:**
  - Canvas surfaces split between `var(--surface-well)`, `var(--background)`, and `var(--goat2-canvas, #FFFFFF)` (`SettingsPageShell.tsx:27`, `GeneralSettingsPage.tsx:126, 185`, `AppearanceSettingsPage.tsx:15`, `SettingsRouteContent.tsx:343`, `MemoryStorageSettingsPage.tsx:46`, `SecuritySystemSettingsPage.tsx:91, 156`, `projects/styles.tsx:7`).
  - Nested `overflow: "auto"` + duplicate `<h1>` when embedding sub-pages: `GeneralSettingsPage.tsx:162-181` (embeds `ShortcutsSettingsMain`, `VoiceSettingsMain`, `SnapShotSettingsMain` with triple scroll shells & triple `<h1>`), `ProjectsGitSettingsPage.tsx:80-211` (embeds `SourceControlSettingsMain` with duplicate `<h1>` & double padding), `RoutinesSettingsPage.tsx:321-325` (embeds `RoutinesGlobalSettingsMain` with nested `<main>`, duplicate `<h1>`, nested scroll shell & nested card), `ChannelsSettingsPage.tsx:380` (duplicate `<h1>` when embedded in `BotsChannelsSettingsPage`), `SecuritySystemSettingsPage.tsx:162` (wraps scrolling `PermissionsPage.tsx:351` and `DeveloperSettingsPage.tsx:95`).
- **`SettingsScopeSentence` keyboard/escape & overlay tokens:** `apps/web/src/settings/settingsScope.tsx:479-481, 553` uses `var(--goat2-surface)` instead of `var(--surface-popover)` for L3 dropdown menu, lacks `isImeComposingEvent` + `consumeEscape` + trigger focus restoration on Escape, and lacks ArrowUp/ArrowDown menu navigation.
- **`OnboardingDiagnosticsBanner` Escape shadowing:** `apps/web/src/settings/onboarding/OnboardingDiagnosticsBanner.tsx:176-185` bubble-phase Escape is preempted by `SettingsNav`'s window capture-phase Escape listener, exiting Settings instead of collapsing diagnostics; `copyStatus` also stays stale across `error` prop changes.

### 2. Typography Floor (`< 12px`, `FE-TYPO-FLOOR-01`) & Font Stack Drift
- **60+ sub-12px instances** across live Settings screens (`text(11, ...)`, `mText(10|11, ...)`, `text-[11px]`, `text-2xs`, `text-3xs`, `font-size: 10|11px`):
  - App group: `AppearanceSettingsScreen.tsx:485, 642`, `AccountProfileCard.tsx:106`, `VoiceSettingsPage.tsx:456, 545`, `components/settings/AboutVersionTitle.tsx:26`, `FontFamilyPicker.tsx:163`, `KeybindingsSettings.tsx:510`, `RedactedSensitiveText.tsx:49`, `CustomModelEditor.tsx:165, 197`.
  - Agents group: `BotsChannelsSettingsPage.tsx:307`, `bot/BotPicker.tsx:26-27`, `slackSettingsStyles.ts:28`, `SlackSettingsPage.tsx:580`, `SlackSetupParts.tsx:283, 311`, `SlackToolOptInsPanel.tsx:99`, `SlackAccountLinkingPanel.tsx:67`, `SlackSetupWizard.tsx:173, 223`.
  - Controls group: `ComputerUsePlatformReadinessCard.tsx:84, 367, 632`, `ComputerUseSettingsPage.tsx:730, 746`, `ComputerUseCursorSettingsCard.tsx:104`, `SecretsSettingsPage.tsx:447`, `secrets/SecretCreatePanel.tsx:204, 326, 335`, `secrets/SecretRowCard.tsx:288, 294, 298`.
  - Workspace group: `ProjectsSettingsPage.tsx:406`, `SourceControlSettingsPage.tsx:322`, `projects/AddProjectCard.tsx:401, 430, 723`, `ProjectCheckoutsCard.tsx:176`, `ProjectIconBadge.tsx:97, 266`, `ProjectScriptsCard.tsx:187, 321, 338, 381`, `memory/MemoryDreamingBar.tsx:296`, `MemoryDreamReviewCard.tsx:89`, `MemoryFileTree.tsx:217`, `MemoryFileView.tsx:58`.
  - System / Routines / Scope: `DeveloperSettingsScreen.tsx:77, 90, 428, 445`, `MachinesSettingsPage.tsx:265`, `machines/HubRoleControls.tsx:43, 547`, `MachineAvailabilityBadge.tsx:26`, `MachineControls.tsx:721, 773`, `MachinesSubpages.tsx:406, 581`, `PermissionsPage.tsx:403, 438`, `settingsScope.tsx:540, 636, 638`, `RoutinesSettingsPage.tsx:409, 415, 421, 436, 478`, `routines/RoutineRowCard.tsx:223, 304, 311, 337, 344`, `RoutineCreationCard.tsx:168, 174`, `RoutinesGlobalSettingsMain.tsx:293, 320`, `RoutineCreatePanel.tsx:259, 365, 397, 437, 455`, `routines/routines.css:184, 253, 371, 394`, `setup/setupChecklist.css:77`.
- **Hardcoded `"SF Pro", system-ui, sans-serif`** overriding `--font-sans` (drops Pretendard / Inter on Korean & non-macOS): `DevicesSettingsPage.tsx:31, 42`, `DevicesSection.tsx:24`, `memory/memoryStyles.css:89`, `machines/MachineControls.tsx:14`, `onboarding/OnboardingDiagnosticsBanner.tsx:32-33`, `onboarding/SetupChecklistSection.tsx:35`, `routines/routines.css:76+`, `setup/setupChecklist.css:37, 76, 117`.

### 3. Raw Technical Text, Slugs, Enums & Missing Localization
- `apps/web/src/settings/SnapShotSettingsPage.tsx:608`: raw `ui.lastCapture.mode` (`"interactive"` / `"window"`) in `<StatusPill>` instead of localized mode label.
- `apps/web/src/AppearanceSettingsScreen.tsx:362, 376`: hardcoded English `"unknown error"` fallback.
- `apps/web/src/WorktreeSettingsSection.tsx:54`: hardcoded English `"Worktree cleanup settings failed."`.
- `apps/web/src/settings/BotsChannelsSettingsPage.tsx:305`: cryptic `<StatusPill label="*" tone="warn" />` instead of localized unsaved label (`settings.bot.picker.unsaved`).
- `apps/web/src/settings/SlackSettingsPage.tsx:743, 847`: hardcoded `"bot-id"` placeholder and `"Slack"` title instead of localized keys.
- `apps/web/src/settings/ChannelCommonParts.tsx:413, 484, 523, 544, 553, 565, 766` & `SlackAccountLinkingPanel.tsx:67, 111`: raw ISO timestamps (`expiresAt`, `linkedAt`) instead of `Intl.DateTimeFormat(locale)`, plus raw host error strings bypassing `<HostErrorText>`.
- `apps/web/src/SkillsMcpSettingsScreen.tsx:189, 211, 232, 359, 448, 890, 911`: raw host error strings without `<HostErrorText>` and raw `server.transport` enum display.
- `apps/web/src/settings/bot/ui.tsx:32-34`: `InlineError` bypasses `<HostErrorText>`.
- `apps/web/src/settings/memory/MemoryFileView.tsx:456, 644` & `MemoryEditor.tsx:90, 266`: raw `dreamStage` enum (`"collect"`, `"consolidate"`, `"gate"`, `"commit"`) interpolated directly into localized status strings.
- `apps/web/src/settings/memory/MemorySearchPanel.tsx:300-301`: hardcoded English ``Lines ${hit.line}-${hit.endLine}`` / ``Line ${hit.line}``.
- `apps/web/src/settings/memory/MemoryFileTree.tsx:125, 538`: hardcoded `"User Preferences"` and raw `botId` slug/UUID as bot folder label.
- `apps/web/src/settings/memory/MemoryConfigureTab.tsx:463, 483`: raw semantic error strings without `<HostErrorText>`.
- `apps/web/src/settings/memory/MemoryHistoryTab.tsx:145`: hardcoded `"UTC"` timestamp formatting instead of locale-aware `Intl.DateTimeFormat`.
- `apps/web/src/settings/ArchivedThreadsPage.tsx:41`: falls back to raw `projectId` UUID/slug instead of folder basename or localized fallback.
- `apps/web/src/settings/DevicesSection.tsx:113, 132`: raw lowercase wire `platform` (`ios`, `android`) instead of normalized `iOS` / `Android`.
- `apps/web/src/settings/PasskeysStatusRow.tsx:290-294`: stray leading `·` separator when `requiresUserPresence` is false.
- `apps/web/src/components/settings/OpenSourceLicenses.tsx`: entire panel uses unlocalized English strings (route through `useWebT()` across all 9 locales).
- `apps/web/src/settings/machines/MachinesSubpages.tsx:271`: raw ASCII `›` in `SubpageBreadcrumb` instead of already-imported `<ChevronRight color={FAINT} />`.

### 4. Color Restraint, Dark-Mode Contrast & Structural Polish
- **Dark-mode contrast defect (P1):** `apps/web/src/settings/ArchivedThreadsPage.tsx:25, 307` paints destructive red button background with `var(--goat2-primary-ink)` (resolves to `#111215` dark charcoal in dark mode) instead of crisp white ink (`#FFFFFF`).
- **Color restraint (`FE-COLOR-RESTRAINT-01`):**
  - `ComputerUseSettingsPage.tsx:723-751`: chromatic blue/green static metadata pills -> neutral `--surface-code-well` + `--border-subtle`.
  - `PermissionsPage.tsx:379` & `machines/MachineControls.tsx:575`: `role="alert"` errors painted muted grey -> `var(--signal-danger-text, var(--goat2-danger, #B42318))`.
  - `routines/routines.css:339` & `setup/setupChecklist.css:88`: retired green dots outside Fleet -> monochrome `--fg-primary` / `--fg-muted`.
  - `secrets/secrets.css:2` & `SlackSettingsPage.tsx:45`: stale `#2F6FED` focus ring fallback -> `var(--signal-needs, #0169CC)`.
  - `SkillsMcpSettingsScreen.tsx:619, 629`: native transport radio inputs use OS chromatic blue -> `accent-[var(--fg-primary)]`.
  - `memory/MemoryStorageMeter.tsx:186` & `MemorySyncPanel.tsx:429`: green completion text -> neutral ink/muted.
- **Unstyled controls, hover state & state leaks:**
  - `PullRequestWatchPolicyCard.tsx:32, 42, 50, 60-61`: `SECONDARY_BUTTON` misapplied to `<select>`/`<input>`, unstyled `<p role="status">` / `<div role="alert">`.
  - `SourceControlSettingsPage.tsx:370`: unstyled `<select>` for GitHub account.
  - `memory/MemoryFileTree.tsx:471, 538`: unstyled entity kind filter buttons and bot folder toggle buttons.
  - `ProjectsSettingsPage.tsx:538` + `projects/ProjectTaskFolderSecretsCard.tsx:137, 167-183`: renders empty Secrets section when `onCheckSecrets` is absent; path input missing `aria-label`.
  - `memory/MemoryFileView.tsx:331-332`: React `onMouseEnter`/`onMouseLeave` hover state violates `MOTION-HOVER-01` (replace with pure CSS `:hover`/`:focus-within`).
  - `memory/memoryStyles.css:24, 39` & `routines/routines.css:43, 117, 140, 188, 224, 305, 438`: symmetric `120–150ms` hover transitions -> `0ms` enter / `90ms ease-out` leave.
  - `MachinesSettingsPage.tsx:428`: `<HubRoleSection>` not keyed by `machine.status.machine.nodeId` -> leaks confirm/error/notice state across machines.
  - `CertTrustSettingsCard.tsx:177-195`: `textOverflow: "ellipsis"` missing `whiteSpace: "nowrap"`, plus nested bordered cards inside `CARD_STYLE`.
  - `routines/RoutineCreatePanel.tsx:81, 186-187, 316-336` & `RoutinesGlobalSettingsMain.tsx:246-266`: form reset ignores saved global defaults; schedule radiogroups lack roving `tabIndex` + arrow-key navigation.
  - `onboarding/SetupChecklistSection.tsx:451, 471`: hardcoded `aria-controls` ID stays set when collapsed -> `useId()` + conditional `aria-controls`.
  - `bot/LifecycleCard.tsx:86`: `<strong>` defaults to `fontWeight: 700` -> explicit `fontWeight: 600`.

### 5. UX-STATE-01 Loading Skeletons, Empty CTAs & Error Recovery
- **Blank / bare-text loading states -> structured `<SettingsSkeleton />` (`role="status"`, `aria-busy="true"`):**
  - `DevicesSettingsPage.tsx:161` (`<Suspense fallback={null}>`)
  - `ProjectsGitSettingsPage.tsx:37-38, 146-149` (misclassified loading inside `role="alert"`)
  - `StorageSettingsScreen.tsx:214-220`
  - `SourceControlSettingsPage.tsx:289-291`
  - `BotsChannelsSettingsPage.tsx:190-193, 274-277`
  - `AccountProfileCard.tsx:351-355`, `ActiveWebSessionsCard.tsx:241-244`
  - `memory/MemoryExternalSources.tsx:128`, `MemoryScopedView.tsx:263-265`, `MemoryDreamReviewCard.tsx:12`
- **Dead-end empty & error states -> clear recovery / next action:**
  - `BotsChannelsSettingsPage.tsx:229` (blank `null` on missing `botId` -> structured not-found card with Back CTA), `:255` (`remote.error` in `role="alert"` + `<HostErrorText>`), `:278` (distinct empty state text instead of repeating subtitle).
  - `bot/ProactiveBotCard.tsx:275-287`: surface `auditError` with Retry button instead of silently showing `"No activity yet"`.
  - `memory/MemoryHistoryTab.tsx:329-333, 373-376`: wire `onRetry` on error banner + `"Show all"` reset button on filtered-empty state.
  - `memory/MemoryOverviewTab.tsx:265-269` & `MemoryFileView.tsx:436-439, 701-705`: wire `onRetry` button on load-error banners.
  - `memory/MemoryExternalSources.tsx:123-127`: add Retry button on initial fetch failure.
  - `memory/MemoryFileTree.tsx:332-335`: add `"Show all"` reset CTA when `scopeFilter` matches 0 files.
  - `ProjectsGitSettingsPage.tsx:150-154`: add inline `"Add project"` CTA in empty projects state.

---

## Implementation Plan (Phase B)

1. **Workstream 1 — Shared Chrome, Transitions & Focus:**
   - Enhance `settingsChrome.css`, `SettingsNav.tsx`, `SettingsPageShell.tsx`, `SettingsRouteContent.tsx`, `SettingsListDetail.tsx`, `FoldedSettingsSection.tsx`, `projects/styles.tsx`, `settingsScope.tsx`.
   - GPU-composited `150ms` route/tab crossfade (`opacity` + `translateY(3px)`), `prefers-reduced-motion: reduce` safe.
   - Search query highlighting in `SettingsNav`, recessed keycap `SettingsSegmentTabs`, tactile `SettingsDrilldownRow` hover/focus, `SELECT_STYLE` chevron indicator, `<SettingsSkeleton />` primitive, Settings-wide `:focus-visible` (`--signal-needs`) & `:hover` rules, `SettingsScopeSentence` keyboard/escape compliance + `--surface-popover`.
2. **Workstream 2 — Typography Floor & Font Stack Hygiene:**
   - Lift all sub-12px sizes to `12px` (`text(12, ...)`, `mText(12, ...)`, `text-xs`, `12px`) across owned live Settings files.
   - Replace hardcoded `"SF Pro"` literals with `var(--font-sans, ...)` across owned Settings files.
3. **Workstream 3 — Zero Raw Text / Slugs / Enums & 9-Locale i18n:**
   - Fix all raw enums/UUIDs/timestamps/unlocalized strings listed above and add every new key cleanly across all 9 locales (`en, ko, ja, zh, de, es, fr, pt-BR, ru`) in `settings.*.json`.
4. **Workstream 4 — Color Restraint, Contrast, Structural & Behavior Fixes:**
   - Fix dark-mode destructive Delete contrast in `ArchivedThreadsPage`, neutral metadata pills in `ComputerUseSettingsPage`, danger alert color in `PermissionsPage`/`MachineControls`, embedded mode for `SourceControlSettingsMain`/`VoiceSettingsMain`/`SnapShotSettingsMain`/`RoutinesGlobalSettingsMain`/`ChannelsSettingsPage`, `PullRequestWatchPolicyCard` controls, `MemoryFileTree` button styles, `MemoryFileView` CSS hover, `HubRoleSection` key, `CertTrustSettingsCard` truncation/flattening, `OnboardingDiagnosticsBanner` capture-phase Escape, `SetupChecklistSection` `useId()`, `RoutineCreatePanel` defaults & radiogroup keyboard nav.
5. **Workstream 5 — UX-STATE-01 Loading Skeletons, Empty CTAs & Error Recovery:**
   - Replace bare/blank loaders with `<SettingsSkeleton />` and wire Retry / Reset / Back CTAs on every dead-end empty/error state identified above.
6. **Tests & Verification:**
   - Add/update focused unit & browser tests (`settingsChrome.css.test.ts`, `SettingsUnifiedIA.test.tsx`, `SettingsFleetIA.browser.test.tsx`, `AboutSettingsScreen.test.tsx`, `ShortcutsSettingsScreen.test.tsx`, `McpOAuthRow*.test.tsx`, plus new regression tests for route/tab transitions, search highlight, scope escape/focus, dark-mode delete button contrast, raw-enum localization, and UX-STATE-01 states).
   - Run full verification suite, capture real Light & Dark browser screenshots across Settings surfaces, upload via `scripts/pr-evidence-upload.sh`, and run Dual C-Gate review.

---

## Dual A-Gate Review & Plan Adjustments

Reviewed independently by:
- **Reviewer A1 (`codex / anthropic/claude-opus-5-5`):** `REQUEST_CHANGES` (0 P0, 3 P1)
- **Reviewer A2 (`antigravity / gemini-4-neon`):** `REQUEST_CHANGES` (0 P0, 8 P1)

All P1 findings from both reviewers are resolved directly into the Phase B plan:
1. **Dark-mode contrast (A1 #1, A2 #1, A2 #8):** Dropped the planned `ArchivedThreadsPage` white-ink flip (dark `--goat2-danger` is `#F87171` with `--goat2-primary-ink` `#111215` at 6.91:1; white would drop to 2.77:1). Added the real Dark-mode contrast fix in `MachinesSettingsPage.tsx:403` (`SECURITY_RED` `#DC2626` on `#171B22` = 3.48:1 -> `var(--goat2-danger-text, #B42318)` = 6.24:1 Dark / 6.57:1 Light). Used `var(--goat2-danger-text)` consistently (defined in `app.css:94,203`).
2. **GPU-composited route/tab crossfade safety (A1 #2, A2 #4):** Keyframe ends at `transform: none` with `animation-fill-mode: backwards` only (no persistent `transform` or `will-change` containing block trapping `position: fixed` dialogs/drawers), disabled under `@media (prefers-reduced-motion: reduce)`. Animate `[data-control-hub-panel]` inside `ControlSettingsHub` by `activeTab` (never remounting `ControlSettingsHub` or `SettingsScopeProvider`), and non-Control pages by `activeSettingsPath` only (never `#hash`/`?scopeMachine=`).
3. **Zero new `useEffect` hooks & file-line ratchets (A1 #3, A2 #2, A2 #3):**
   - `OnboardingDiagnosticsBanner` sets `data-settings-escape-owner="true"` while expanded/dismissible; `SettingsNav.tsx` skips its capture-phase `onReturn` when `target.closest('[data-settings-escape-owner="true"]')` (zero new effects). `copyStatus` tracks `{ error, status }` during render.
   - `SettingsScopeSentence` adds Escape `consumeEscape` + `isImeComposingEvent` + arrow-key menu nav + trigger focus restore inside its existing `document` keydown listener.
   - Keep `MemorySettingsPage.tsx <= 1000` lines (`993` currently) by putting helpers in `memory/memoryPageHelpers.ts`, and keep `<SettingsSkeleton />` inside `SettingsPageShell.tsx` (never adding files under `apps/web/src/components/`).
4. **WAI-ARIA `SettingsSegmentTabs` keyboard nav (A2 #7):** Added roving `tabIndex={active ? 0 : -1}` and `ArrowLeft`/`ArrowRight`/`Home`/`End` keyboard switching with IME guard to `SettingsSegmentTabs` in `SettingsPageShell.tsx`.
5. **Test-pinned invariants & embedded defaults (A1 P2, A2 #5, A2 #6):**
   - Preserve verbatim `[data-settings-nav] [data-settings-section]:focus-visible` (`--goat2-focus-ring`) and `PAGE_COLUMN.padding === "28px min(28px, 5vw) 48px"`.
   - `<SettingsSkeleton />` forwards `data-*` attributes and renders localized status text inside `role="status" aria-busy="true"`.
   - Gate embedded layout downgrades (`<h2>`, no `<main>` / nested `overflow: auto`) strictly on `embedded = true` (default `false`) while preserving all section anchor IDs and `?scopeMachine=`.
   - Update `MemoryFileView.test.tsx:155` for localized `dreamStage`; keep `MemoryHistoryTab` UTC day-bucket determinism; keep `singleHexTokens.test.ts` compliant in `ProjectsSettingsPage.tsx`; keep `OpenSourceLicenses` error-code mapping inside React with IME-safe Escape; update remaining stale `#2F6FED` fallbacks in `projects/styles.tsx:128` and `RoutineRowCard.tsx:43`.
   - Note: Current Settings nav has 5 groups · 15 canonical pages (`SettingsNav.tsx:76-123`); keep Settings IA structure unchanged.

---

## Phase B Implementation Summary
All 5 workstreams implemented strictly within owned Settings scope (`apps/web/src/settings/**`, `apps/web/src/components/settings/**`, `apps/web/src/*Settings*.tsx`, `apps/web/src/WorktreeSettingsSection.tsx`, `apps/web/src/i18n/translations/*/settings.*.json`):
1. **Shared Chrome, Motion, Focus & Tactility:** Added GPU-composited `160ms` `settings-panel-enter` (`transform: none` + `backwards`, `prefers-reduced-motion` safe) in `settingsChrome.css`; added `<SettingsSkeleton />`, WAI-ARIA roving `tabIndex` + arrow/Home/End nav + carbon bevel keycaps to `SettingsSegmentTabs`, tactile back button & drill-down chevron nudge in `SettingsPageShell.tsx`; added search `<mark data-settings-search-mark>` & `[data-settings-escape-owner="true"]` Escape guard in `SettingsNav.tsx`; standardized canvas to `var(--surface-well, ...)`; added IME-safe Escape/arrow navigation to `settingsScope.tsx` (zero new `useEffect`).
2. **Typography Floor & Font Standardization:** Lifted all sub-12px text (`10px`/`11px`/`text-2xs`/`text-3xs`) to `>= 12px`, replaced hardcoded `"SF Pro"` with `var(--font-sans, ...)`, and standardized SVG stroke widths to `1.75` across Settings pages and components.
3. **9-Locale i18n & Zero Raw Enum/Technical Slugs:** Localized SnapShot capture modes, Skills & MCP transport labels, Memory dream stages/line labels/reset labels, Appearance unknown error, Worktree cleanup fallback, Devices platform labels (`iOS`/`Android`), Bots unsaved pill, and full `OpenSourceLicenses` modal across all 9 locales (`en, ko, ja, zh, de, es, fr, pt-BR, ru`). Wrapped raw host error strings in `<HostErrorText>`.
4. **Color Restraint, Dark-Mode Contrast & Behavioral Fixes:** Fixed `MachinesSettingsPage.tsx` dark-mode contrast (`--goat2-danger-text`), keyed `<HubRoleSection>` by `nodeId`, removed stray leading `·` in `PasskeysStatusRow.tsx`, added `whiteSpace: "nowrap"` truncation in `CertTrustSettingsCard.tsx`, fixed `OnboardingDiagnosticsBanner` Escape yielding & render-keyed `copyState`, neutral static metadata pills in Computer Use / Projects / Routines / Memory / Setup, `embedded` mode support on nested Settings mains (`Voice`, `SnapShot`, `Permissions`, `Developer`, `SourceControl`, `Channels`, `RoutinesGlobal`), and `RoutineCreatePanel` reset to global defaults + roving radio keyboard nav.
5. **UX-STATE-01 Loading, Empty & Error Recovery:** Replaced plain text loading states with `<SettingsSkeleton />`, added Retry controls across Memory (`Overview`, `FileView`, `History`, `ExternalSources`) and `ProactiveBotCard` audit log, added `"Show all"` filter reset buttons in Memory tree/history, added `"Add project"` empty CTA in `ProjectsSettingsPage`, and surfaced structured not-found/empty cards in `BotsChannelsSettingsPage`.

## Phase C Verification Proofs (Pre-C-Gate)
- `scripts/disk-preflight.sh`: PASS (314 GB free on juns-Mac-Studio, kache 2.4.0 ok)
- Settings unit tests (`vitest run --project unit --project unit-compiled` across all 136 Settings test files): **136 passed (136), 953 passed (953), 0 failed** + 7 updated/new test files (**7 passed, 37 tests passed**).
- Settings real-Chromium browser tests (`vitest run --project browser` across 6 files including `SettingsFleetIA.browser.test.tsx` with `position: fixed` viewport-anchor check after route & tab animations): **6 passed (6), 13 passed (13), 0 failed**.
- `pnpm -r typecheck`: PASS (0 errors across all packages/apps).
- `pnpm lint:oxlint`: PASS (0 errors).
- `pnpm check:i18n`: PASS (9 languages, 10,869 keys, 0 missing, 0 problems, 0 new/stale hardcoded UI entries).
- `pnpm check:ratchets`: PASS (`file-lines-over-1000: 0/0`, `MemorySettingsPage.tsx: 996 lines`, `react-effect-hooks: 139/139`, `react-effect-hooks-justified: 395/395`, `web-components-dir-files: 711/711`, `frontend-layer-violations: 0/0`).
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: PASS (`entry JS: 4,831,403 B raw, 1,421,803 B gzip`; `entry bundle check passed`).
- Real-browser Light & Dark 1440×900 @2x screenshots captured and visually verified across General, Bots & Channels, Appearance, Memory (populated `/?fake=memory`), Storage, and Computer Use / Control.
- `node scripts/check-discipline.ts origin/goat2 HEAD` on `1d17949cf57119e05204fd99377550b7ccb0ea0b`: `discipline: 0 finding(s)`.

## Dual C-Gate Review & Round-1 Resolution
1. **Reviewer C1 (`codex / anthropic/claude-opus-5-5`, `thr_5538d4a2d928413dac9dccb12892537a`):** `REQUEST_CHANGES` — 0 P0, 1 P1 (inline `all: "unset"` / inline `backgroundColor`/`border` overriding `settingsChrome.css` `:focus-visible` and `:hover` rules), 6 P2 (double chevron on native selects, Memory bot-folder hover, offline "Bot not found", ⌘K/`/` inside diagnostics banner, embedded `<section>` for `RoutinesGlobalSettingsMain`, Slack button hover).
2. **Reviewer C2 (`antigravity / gemini-4-neon`, `thr_9eef7feb58574529b8abb7dd6b67a0b8`):** `REQUEST_CHANGES` — 0 P0, 2 P1 (same CSS cascade + double focus ring exclusion on shadcn/Base UI controls; inline `all: "unset"` in `MemoryFileView.tsx` & `MemoryFileTree.tsx` overriding `memoryStyles.css`), 4 P2 (`consumeEscape` in `OnboardingDiagnosticsBanner`, offline "Bot not found", embedded `DeveloperSettingsMain` `flex: "none"`, redundant `[data-settings-page] select` chevron + `#2F6FED` in `RoutineCreationCard.tsx`).
3. **All P1 and P2 findings fixed:**
   - Moved base reset/background/border/color/active styles into `settingsChrome.css` and removed conflicting inline `all: "unset"` / `backgroundColor` / `border` from `SettingsPageShell.tsx`, `SettingsNav.tsx`, and `settingsScope.tsx`; added `!important` on `:focus-visible` while excluding `[data-slot="button"|"input"|"textarea"]` and `[data-settings-disclosure]`; removed redundant `[data-settings-page] select` chevron rule.
   - Replaced inline `all: "unset"` on Memory Forget & bot-folder buttons (`MemoryFileView.tsx`, `MemoryFileTree.tsx`) and reinforced `.memory-tree-btn` / `.memory-danger-btn` hover in `memoryStyles.css`.
   - Fixed all P2s: `online && caughtUp` guard on `data-bot-not-found` (`BotsChannelsSettingsPage.tsx`), scoped `[data-settings-escape-owner="true"]` to Escape only (`SettingsNav.tsx`), `consumeEscape(event)` in `OnboardingDiagnosticsBanner.tsx`, `<section>` wrapper when embedded (`RoutinesGlobalSettingsMain.tsx`), `flex: "none"` when embedded (`DeveloperSettingsPage.tsx`), neutral hover rule in `SlackSettingsPage.tsx`, and `var(--signal-needs, #0169CC)` in `RoutineCreationCard.tsx`.
   - Added real-Chromium assertions in `SettingsFleetIA.browser.test.tsx` proving `:focus-visible` `outlineStyle === "solid"` on Tab focus and non-transparent `:hover` backgrounds on drilldown rows and inactive tabs, plus `⌘K` unit test in `SettingsNav.test.tsx`.
   - Re-verified: 6/6 Settings browser test files (13 tests) + 10/10 affected Settings unit test files (95 tests) PASS.
