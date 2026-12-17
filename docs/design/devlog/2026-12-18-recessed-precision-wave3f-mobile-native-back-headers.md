# Recessed Precision — Wave 3F: Mobile Unified Native Back-Button / Pinned Headers, Settings Progressive Disclosure & Weird-SVG Cleanup

- **Date:** 2026-12-18
- **Branch:** `goat/a32784e4` (branched from `origin/goat2` `9144f5800a1`)
- **Scope:** Exclusive `apps/mobile/**` + this devlog (zero edits outside `apps/mobile/**`)
- **Canon references:** `DESIGN.md` (§2.1, §2.2, §10.2), `docs/MOTION.md`, `apps/mobile/src/features/settings/components/SettingsScreen.tsx:49-78`, `apps/mobile/src/components/ui/AppBar.tsx:70-83`, `apps/mobile/src/components/ui/AppBar.android.tsx:90-96,169`

## Plan (P) — 4-Layer Vertical Wiring (Work Class: C3)

### 1. Shared Pinned Sub-View Header Primitive (Core UI Contract)
- Create `apps/mobile/src/components/ui/PinnedSubViewHeader.tsx`: a single canonical, always-pinned, opaque top bar (`INV-01`, `INV-06`, `INV-07`, `INV-10`) for internal sub-views, inline drill-downs, and non-route sheets that do not push a stack route.
- Guarantees: sits strictly **outside** `<ScrollView>` / `<ScreenScrollView>`, `>= 44×44pt` (`min-h-[44px] min-w-[44px]`) touch targets on back/close controls, monochrome `chevron.left` / `xmark` glyphs (`SymbolView`), optional title and trailing slot, zero Reanimated loops, single safe-area handling.

### 2. Exhaustive Native Back-Button & Pinned Header Unification
- **Stack Route `ArtifactViewer`** (`apps/mobile/src/Stack.tsx:667-670`, `ArtifactViewerScreen.tsx`, `ArtifactsBrowser.tsx`):
  - Replace `options: { headerShown: false }` in `Stack.tsx` with `{ ...SOLID_HEADER_OPTIONS, headerShown: Platform.OS !== "android", title: "Artifact" }`.
  - Mount canonical `<AppBar title={...} subtitle={...} sidebar={false} onBack={() => navigation.goBack()} />` across ALL `ArtifactViewerScreen` states (denied, cache loading, artifact loading/waiting/failed, ready), removing manual `paddingTop: insets.top` (no double top inset) and removing the ad-hoc loading `Back to artifacts` button.
  - Pass `useNativeHeader` from `ArtifactViewerScreen` to `ArtifactsBrowser` so there is strictly ONE header per route (zero double headers).
  - In `ArtifactsBrowser` standalone viewer mode (`!useNativeHeader`), lift the `Back to artifacts` bar **outside and above `<ScrollView>`** via `PinnedSubViewHeader` so scrolling never moves it out of view.
- **Stack Route `MediaStudio`** (`apps/mobile/src/Stack.tsx:671-675`, `MobileMediaStudioScreen.tsx`):
  - Replace `options: { headerShown: false }` in `Stack.tsx` with `{ ...SOLID_HEADER_OPTIONS, headerShown: Platform.OS !== "android", title: "Media" }`.
  - Replace both disconnected & connected ad-hoc `SafeAreaView` + `chevron.left` headers in `MobileMediaStudioScreen.tsx` with canonical `<AppBar />` (`onBack={() => navigation.goBack()}`, `sidebar={false}`, native right action for Cancel / Providers), keeping bottom/side safe area only (zero double top inset, preserving iOS swipe-back).
- **Library / Host Memory Browser** (`LibraryTabScreen.tsx:460,628`, `HostMemoryBrowser.tsx:350,470`):
  - Refactor `HostMemoryBrowser` so it owns its internal `<ScrollView>` (receiving `bottomClearance` and optional `footer` for `MobileBotMemory`) and renders `PinnedSubViewHeader` **outside and above `<ScrollView>`** for both document reader (`Back to memory list`) and folder drill-down (`Back to all memory folders`), plus Android `useHardwareBack` to pop reader -> folder -> root.
  - In `LibraryTabScreen`, stop wrapping `HostMemoryBrowser` in an outer `<ScrollView>` when the live host memory segment is active so folder/document back navigation stays permanently pinned.
- **Local Close / Back Unification**:
  - `apps/mobile/src/features/settings/goat-settings-screens.ts` (`SettingsMemory`): set `headerTransparent: false` so pinned sub-view headers & banners inside `SettingsMemoryRouteScreen` sit cleanly below the native iOS navigation bar with zero overlap.
  - `apps/mobile/src/features/settings/MemoryEditor.tsx:148-149`: lift `Close editor` out of `<ScreenScrollView>` into a pinned `PinnedSubViewHeader` (+ Android `useHardwareBack`).
  - `apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:1333-1334`: lift `Close details` out of `<ScreenScrollView>` in `MemoryDetails` into a pinned `PinnedSubViewHeader` (+ Android `useHardwareBack`).
  - `apps/mobile/src/features/threads/ComposerUsageLimits.tsx:35,63`: lift the `xmark` dismiss button into a pinned card header row outside `<ScrollView>` so scrolling accounts never hides dismiss.
  - `apps/mobile/src/features/goat-bot/MobileBotTemplateSheet.tsx:74,159-163`: add pinned `PinnedSubViewHeader` outside `<ScrollView>` with `Cancel` close button (`>= 44×44pt`) and step-2 `Choose another template` back button (`request === undefined`), preserving `busy` guards and `onRequestClose`.

### 3. Mobile Settings Progressive Disclosure & Weird-SVG Cleanup
- `apps/mobile/src/features/settings/ProjectActionsSettings.tsx:218-227`: collapse raw command walls into compact 1-line `SettingsDisclosure` rows (title + source summary collapsed; selectable monospace command revealed on expand).
- `apps/mobile/src/features/settings/SettingsServerControlsRouteScreen.tsx:637-689`: consolidate `supportedSkills` into a single `"Built-in skills"` `<SettingsSection>` with compact 1-line switch rows (environment scope) and 1-line `SettingsDisclosure` rows expanding to `Inherit / On / Off` choices (project scope).
- Replace all remaining `brain` and `sparkles` UI icons across `apps/mobile/src/**`:
  - Memory icons (`SettingsRouteScreen.tsx:313`, `SettingsMemoryEntryPoints.tsx`, `SettingsMemoryRouteScreen.tsx`, `MemoryV2Screen.tsx`, `CommandPalette.tsx`) -> `"book"`.
  - Memory helper/action rows (`memoryScreenParts.tsx`, `MemorySyncDiagnostics.tsx`, `MemoryProjectPicker.tsx`, `MemoryProjectSettings.tsx`, `MemoryImportSettings.tsx`, `MemorySharingSettings.tsx`) -> semantic geometric icons or omitted where redundant.
  - Pool primary answering computer (`PoolPrimaryCard.tsx:134`) -> `"cpu"`.
  - Context divider (`thread-context-divider.tsx:27`) -> `"circle.inset.filled"`.
  - Remaining `sparkles` icons (`PullRequestAgentRow.tsx`, `PullRequestControls.tsx`, `AssistantMarkdownBlocks.tsx`, `GoatBotModelAndroidMenu.tsx`, `GoatBotEmptyChat.tsx`, `MobileBotSvgChips.tsx`) -> crisp geometric icons (`"wrench"`, `"square.3.layers.3d"`, `"cpu"`, `"book"`).
  - Empty `SPARKLES_ALLOWLIST` in `apps/mobile/src/colorClassCoverage.test.ts` and add a `brain` UI source regression guard.

### 4. Verification Plan
- Unit/Vitest tests (including new red->green assertions that back/close buttons live outside `<ScrollView>` and progressive disclosure collapses raw commands/skills by default).
- `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- Release Hermes iOS Simulator (`GOAT Dev iPhone`) real-boot + paired isolated scratch host (`scripts/mobile-paired-e2e.ts`) with Light & Dark screenshots proving scrolled-down pinned back buttons and header consistency.

## Audit (A-Gate) — Parallel Full-Access Reviews

- **Opus (`anthropic/claude-opus-5-5`, high, full-access):** `CONCERNS` (0 P0, 5 P1, 8 P2):
  1. Settings Memory would stack two headers with conflicting back buttons if `PinnedSubViewHeader` sat under `SettingsScreen`'s `AppBar` -> **Resolved**: extend `SettingsScreen` with `onBack` / `backAccessibilityLabel` overrides (using iOS `headerBackVisible: false` + `unstable_headerLeftItems` + `gestureEnabled: false`, matching `SettingsScheduledTasksRouteScreen.tsx:387-427` & GOAT 1), and drive it from `SettingsMemoryRouteScreen` via `MemorySubHeaderContext` so there is strictly ONE native pinned header (no `headerTransparent` hack needed).
  2. `MobileMediaStudioScreen` `KeyboardAvoidingView` needs `automaticOffset` once a solid native header shifts content down -> **Resolved**: add `automaticOffset`.
  3. `ArtifactViewer` must preserve `SourceBadge` (Live / Cached / Unavailable) when `useNativeHeader` hides the inline back row -> **Resolved**: keep `SourceBadge` visible in the viewer metadata strip.
  4. Reuse `SheetHeader` (`presentation="inline"`) instead of creating a duplicate `PinnedSubViewHeader` component -> **Resolved**: extend `SheetHeader.tsx` / `SheetHeader.android.tsx` with optional `onBack`, `backAccessibilityLabel`, `backLabel`, and `showBottomBorder`.
  5. Update `PoolPrimaryCard.test.tsx:112,117,125` (`"brain"` -> `"cpu"`), remove dead `"brain"` branch in `thread-work-log.tsx:1580,1608`, and guard `goat-bot/` in `colorClassCoverage.test.ts` `sparkles`/`brain` checks -> **Resolved**.
- **Astra (`gpt-6.3-astra`, high, full-access):** `BLOCK` (0 P0, P1s aligned with Opus + 3 extra catches):
  1. Same Settings Memory double-header + `MemoryEditor` pending-save exit guard -> **Resolved** via single `SettingsScreen` header override + `pending` exit guard in `MemoryEditor`.
  2. `HostMemoryBrowser.tsx:175-184,351` late `readFile` promise can reopen reader after pressing Back -> **Resolved**: increment `readSeqRef.current++` and clear `pathToResume.current = null` on Back, coordinate Android hardware back with `LibraryTabScreen` search/tab activity.
  3. `BrowserPreviewRouteScreen.tsx:824` (`BrowserUnavailableScreen`) uses `<SheetHeader>` without `presentation="inline"` while outer stack hides header & gesture (iOS trap) -> **Resolved**: add `presentation="inline"`. Also upgrade `McpAppFullscreenScreen.tsx:94-101` close button to `>= 44×44pt` + theme token tint.
  4. `ComposerUsageLimits` `maxHeight` applies to the whole card including the 44px pinned header -> **Resolved**.


## Build (B) — Implemented Changes (Strictly within `apps/mobile/**`)

1. **Canonical Native & Inline Pinned Header Unification**
   - `apps/mobile/src/components/ui/SheetHeader.types.ts`, `SheetHeader.tsx`, `SheetHeader.android.tsx`: extended `SheetHeader` (`presentation="inline"`) with optional `onBack`, `backAccessibilityLabel`, `backLabel`, `showBottomBorder`, and optional dismiss button (`>= 44×44pt`).
   - `apps/mobile/src/features/settings/components/SettingsScreen.tsx`: added `subViewHost?: boolean`, `onBack?: () => void`, `backAccessibilityLabel?: string` so hosted sub-views drive the single canonical `AppBar` (on iOS: `headerBackVisible: !customBack`, `gestureEnabled: !customBack`, plain `unstable_headerLeftItems` without cross-layer imports; on Android: `AppBar.android.tsx`). Zero ref reads/writes during render.
   - `apps/mobile/src/Stack.tsx`: switched `ArtifactViewer` and `MediaStudio` from `headerShown: false` to `{ ...SOLID_HEADER_OPTIONS, headerShown: Platform.OS !== "android", title: "Artifact" | "Media" }`.
   - `apps/mobile/src/features/artifacts/ArtifactViewerScreen.tsx` & `ArtifactsBrowser.tsx`: mounted canonical `<AppBar>` across all viewer states with separate `liveTitle` state (`onArtifactChange={(record) => setLiveTitle(record.title)}`) so `initialArtifact` stays stable (zero fetch loop) while header title follows live refreshes/renames; removed manual `paddingTop: insets.top`; suppressed duplicate back bar in `useNativeHeader` mode while preserving `<SourceBadge />` in metadata; pinned standalone `Back to artifacts` outside `<ScrollView>`; upgraded Share/More/Versions sheet buttons to `min-h-[44px]`.
   - `apps/mobile/src/features/media-gen/MobileMediaStudioScreen.tsx`: replaced disconnected & connected ad-hoc headers with canonical `<AppBar>`, removed duplicate top safe-area inset (`edges={["left", "right"]}`), and added `automaticOffset` on `KeyboardAvoidingView`.
   - `apps/mobile/src/features/library/HostMemoryBrowser.tsx` & `apps/mobile/src/features/workspace/LibraryTabScreen.tsx`: `HostMemoryBrowser` owns its `<ScrollView>` and pins both reader (`Back to memory list`) and folder (`Back to all memory folders`) bars outside scroll (`>= 44×44pt`), invalidates `readSeqRef` and clears `pathToResume` on Back, gates Android `useHardwareBack` on `active={onScreen && !searchOpen}`, upgrades Refresh to `min-h-[44px] min-w-[44px]`, and preserves `MobileBotMemory` footer across states.
   - `apps/mobile/src/features/settings/memorySubHeaderContext.ts`, `SettingsMemoryRouteScreen.tsx`, `MemoryEditor.tsx`: unified `MemoryDetails` and `MemoryEditor` onto `SettingsScreen`'s single native header via `useEffectEvent` + `MemorySubHeaderContext` (fallback pinned inline `SheetHeader` when standalone); added `usePreventRemove` + pending-save guard + dirty-draft discard confirmation in `MemoryEditor` (with `savedRef` bypassing auto-close on successful save).
   - `apps/mobile/src/features/threads/ComposerUsageLimits.tsx` & `ThreadDetailScreen.tsx`: pinned `"Usage limits"` + `xmark` (`>= 44×44pt`) outside `<ScrollView>` inside card with `maxHeight`, raised `USAGE_LIMITS_PANEL_MIN_HEIGHT` to `96`.
   - `apps/mobile/src/features/goat-bot/MobileBotTemplateSheet.tsx`: pinned inline `SheetHeader` inside `MobileSheetSafeArea` outside `<ScrollView>` with `Cancel` and step-2 back action; `onRequestClose` steps back from step 2 before closing.
   - `apps/mobile/src/features/browser/BrowserPreviewRouteScreen.tsx`: added `presentation="inline"` to `BrowserUnavailableScreen`'s `SheetHeader`.
   - `apps/mobile/src/features/mcp/McpAppFullscreenScreen.tsx`: upgraded close control to `min-h-[44px] min-w-[44px]` with theme token `tintColorClassName="accent-icon"`.
2. **Mobile Settings Progressive Disclosure & Weird-SVG Cleanup**
   - `apps/mobile/src/features/settings/ProjectActionsSettings.tsx`: collapsed raw command walls into 1-line `<SettingsDisclosure>` rows revealing selectable monospace command inside `bg-subtle` on expand.
   - `apps/mobile/src/features/settings/components/BuiltInSkillsSettingsSection.tsx` & `SettingsServerControlsRouteScreen.tsx`: consolidated `supportedSkills` into a single `"Built-in skills"` `<SettingsSection>` using `displayTargets` with 1-line switch rows (environment scope) and 1-line `<SettingsDisclosure>` rows expanding to full description + `Inherit / On / Off` choices (project scope), keeping `SettingsServerControlsRouteScreen.tsx` at 907 lines (under the 1000-line ratchet).
   - Replaced all remaining `brain` and `sparkles` UI icons across `apps/mobile/src/**` with crisp geometric icons (`book`, `cpu`, `wrench`, `square.3.layers.3d`, `thought`); emptied `SPARKLES_ALLOWLIST`, removed the `goat-bot/` exemption for `sparkles`, and added the `brain` UI icon guard in `apps/mobile/src/colorClassCoverage.test.ts`.
   - Updated all 9 locale catalogs under `apps/mobile/src/i18n/translations/*.json` with the 8 new GT-hashed strings (`07bc4906c38909db`, `1ec562d79da1da84`, `3b35649b5196abe6`, `51bebeb9ab0d9ad0`, `9d9ad5727c943c27`, `b9e4cc9f654f85fd`, `dd62cc056d09f25a`, `f8b848d0a0665fbd`).
   - Restored base typecheck compatibility in `apps/mobile/src/features/goat-bot/goatBotFace3d.ts` + `GoatBotFace.tsx` for the `connecting` face state (`halfLid` + `eyesOpacity: 0.72` applied to both eye compositor layers).

## Check (C-Gate) — Parallel Full-Access Reviews & Automated Gates

- **C-Gate Round 1:**
  - **Opus (`anthropic/claude-opus-5-5`, high, full-access):** `REQUEST_CHANGES` — flagged React Compiler `ref.current` render bailouts in `SettingsScreen.tsx` and `memorySubHeaderContext.ts` (`reactCompilerCoverage.test.ts`) and 12 missing translated strings in `en.json` + 8 locale catalogs (`i18n/catalogs.test.ts`). **All fixed.**
  - **Astra (`gpt-6.3-astra`, high, full-access):** `REQUEST_CHANGES` — flagged missing dirty-draft discard confirmation + `usePreventRemove` in `MemoryEditor.tsx` and stale cached title after live refresh/rename in `ArtifactViewerScreen.tsx`. **All fixed.**
- **C-Gate Round 2 & Final Check:**
  - **Opus (`anthropic/claude-opus-5-5`, high, full-access):** **APPROVE** (independently ran `reactCompilerCoverage`, `colorClassCoverage`, `i18n/catalogs`, `MemoryEditor.test.tsx`: 4/4 files, 2149/2149 passed; noted `eyesOpacity` P2, subsequently wired in `GoatBotFace.tsx`).
  - **Astra (`gpt-6.3-astra`, high, full-access):** Round 2 caught a real P1 fetch loop when `setArtifact` fed back into `initialArtifact` on `ArtifactsBrowser` + two P2s (`displayTargets` in `BuiltInSkillsSettingsSection`, `eyesOpacity` in `GoatBotFace.tsx`). Fixed with separate `liveTitle` state + added integrated parent+child regression test `ArtifactViewerScreen.integration.test.tsx` + fixed both P2s -> Astra Final Check: **APPROVE** (independently probed real viewer+browser with cloned JSON responses: 1 GET, 1 text read, live title updated, no duplicate Back).
- **Automated Checks (Fresh Post-Fix Runs):**
  - `pnpm --filter @goat/mobile typecheck`: **PASS** (0 errors)
  - `pnpm check:ratchets`: **PASS** (`mobile-file-lines-over-1000: 26/26`, `frontend-layer-violations: 0/0`)
  - `vp test run` (`ArtifactViewerScreen`, `ArtifactViewerScreen.integration`, `ArtifactsBrowser`, `HostMemoryBrowser`, `LibraryTabScreen`, `MobileMediaStudioScreen`, `MemoryEditor`, all 4 `SettingsMemoryRouteScreen*` suites, `ProjectActionsSettings`, `SettingsServerControlsRouteScreen`, `ComposerUsageLimits`, `MobileBotTemplateSheet`, `PoolPrimaryCard`, `GoatBotFace.avatar`, `GoatBotFace.motion`, `colorClassCoverage`, `i18n/catalogs`, `startupModuleGraph`, `reactCompilerCoverage`): **PASS** (2129/2129 React Compiler, 11/11 i18n catalogs, 8/8 colorClassCoverage, 120/120 startupModuleGraph, 358 + 175 targeted unit/react tests).

## Real Release Hermes iOS Simulator Proof (`GOAT Dev iPhone`)

- **Build:** Built dev-channel `GoatPen.xcframework` + `GoatClientCoreFFI.xcframework` (`verified: 390 global UniFFI functions, SQLite local, no bitcode`), ran `GOAT_MOBILE_REQUIRE_CLIENT_CORE=1 APP_VARIANT=development EXPO_NO_GIT_STATUS=1 npx expo prebuild --platform ios` + `pod install`, and compiled Release Hermes `GOAT2Dev.app` (`xcodebuild -configuration Release -sdk iphonesimulator ARCHS=arm64` with ad-hoc signing) -> **`** BUILD SUCCEEDED **`**.
- **Paired Isolated Scratch E2E:** Installed `GOAT2Dev.app` onto `GOAT Dev iPhone`, paired over a real Pen link to an isolated seeded scratch GOAT Dev host via `node scripts/mobile-paired-e2e.ts --platform ios --name wave3f --open-thread fix` (zero real user data touched), seeded a 24-section `MEMORY.md` and a 24-milestone Markdown artifact (`Recessed Precision Rollout`), and drove every tap/swipe/screenshot strictly through GOAT Phone Use (`device.open` + `screen.phone()`).
- **Verified Visually (Light & Dark, 7 PNGs uploaded via `scripts/pr-evidence-upload.sh` keyed to final head SHA):**
  - App booted cleanly past splash into live paired UI with 0 JS errors.
  - `ArtifactViewer` scrolled to Milestones 20–24 (Dark & Light): single canonical iOS native `<` Back button (`44×44pt`) + title + machine subtitle stays pinned at the top; zero double headers; zero double safe-area top inset; tapping `<` cleanly pops back to Library -> Artifacts.
  - Library `HostMemoryBrowser` scrolled to Sections 22–24 (Dark & Light): `< Memory` bar (`44pt` tall) stays pinned outside `<ScrollView>` above the scrolling body; Refresh button `44×44pt`.
  - Settings root (Dark & Light): crisp geometric `book` icon on Memory row (zero `brain` / `sparkles`).
  - Settings -> Memory (Dark): single unified native `<` Back + `Memory` header matching Thread and ArtifactViewer.
- **Cleanup:** Stopped paired scratch host daemon, shut down all iOS Simulators (`xcrun simctl shutdown all`), and removed scratch screenshots after PR evidence upload.

## NOT RUN

- Full 1,195-file `@goat/mobile` Vitest suite (deferred to `ci:mobile` opt-in workflow on the PR; all 25+ touched/guard/compiler/i18n/startup suites ran locally and passed).
- Android emulator visual boot (`apps/mobile` Android paths verified via typecheck, React Compiler coverage, and unit/react suites including `SheetHeader.android`, `AppBar.android`, and `useHardwareBack` gating).
- Remote `ci:mobile` GitHub Actions workflow (will run on PR after `ci:mobile` label is applied).
