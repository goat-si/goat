# Android A2: Liquid Glass Fallbacks, SF Symbol Parity & GOAT 2 Theme Surfaces

- **Branch:** `goat2_android_a2_glass_icons_theme`
- **Base:** `025fedd378b` (`origin/goat2`)
- **Lane:** Android Neon Swarm — Lane A2 of 4
- **Work Class:** C3 (shared mobile UI surface & icon primitives)

## Plan & Pre-Build Audit

### Scope & Strict Ownership
Owned files touched:
- `apps/mobile/src/components/ui/AppSymbol.tsx` (+ `AppSymbol.test.tsx`)
- `apps/mobile/src/components/ui/GlassSurface.tsx` (+ `GlassSurface.android.test.tsx`)
- `apps/mobile/src/components/ui/GlassBackdrop.tsx`
- `apps/mobile/src/components/ui/Chip.tsx`
- `apps/mobile/src/components/ui/Toolbar.android.tsx`
- `apps/mobile/src/components/ui/SegmentedControl.tsx`
- `apps/mobile/src/components/ui/Notice.tsx`
- `apps/mobile/src/components/ui/AndroidAnchoredMenu.tsx`
- `apps/mobile/src/components/ui/ControlPill.tsx`
- `apps/mobile/src/lib/native-glass-capability.ts`

Not touched: A1, A3, A4, or `*.ios.*` files.

### Audit Findings & Fixes Implemented
1. **Complete SF Symbol -> Android Tabler Icon Mapping (`AppSymbol.tsx`):**
   - AST + `sf-symbols-typescript` (9,177 symbols) scan across all non-test files in `apps/mobile/src/` identified 30+ SF Symbols referenced in menus, toolbars, PR agent tasks, browser menus, file viewers, device preview controls, and widgets missing from `ANDROID_ICON_BY_SF_SYMBOL`.
   - Added subpath `@tabler/icons-react-native/Icon*` imports and mappings for all missing SF Symbols (zero package-root imports).
   - Unified `strokeWidth` from `2` to `1.75` matching `DESIGN.md` `ICON-SYSTEM-01` and `MobileBotSvgChips.tsx`.
   - Added `AppSymbol.test.tsx` (red-first: failed on 30 unmapped symbols before fix, 0 after) guarding both AST-wide SF Symbol coverage and subpath-only Tabler imports.
2. **Android Liquid Glass Fallbacks (`GlassSurface.tsx`, `GlassBackdrop.tsx`, `native-glass-capability.ts`):**
   - Unified `GlassSurface.tsx` to use `supportsNativeLiquidGlass(Platform.OS, isGlassEffectAPIAvailable())`.
   - Replaced invisible Dark-mode `border-border` (`#2f2f2f` on `#2c2c2c`) with crisp `border-input-border` on Android fallback surfaces (`chrome !== "none"`).
   - Added grounded CSS `boxShadow` with `elevation: 0` on Android API 28+ (`androidSupportsBoxShadow`) and gentle `elevation: 2` fallback for API 24–27 where `OutsetBoxShadowDrawable` is unavailable, avoiding harsh Material 2 drop shadows.
   - Preserved explicit `fallbackClassName` background classes (including variant prefixes like `android:bg-card` / `dark:bg-sheet`, excluding `bg-transparent`) by skipping opaque `GlassBackdrop` overlay when `fallbackColor === undefined`.
   - Updated `GlassBackdrop.tsx` on Android to composite translucent `fallbackColor` over `--color-screen` via `flattenThemeColor` instead of forcing alpha to `1` via `themeColorWithAlpha`.
3. **Android Surface, Chip, Toolbar & Control Contrast (`Chip.tsx`, `Toolbar.android.tsx`, `SegmentedControl.tsx`, `Notice.tsx`, `AndroidAnchoredMenu.tsx`, `ControlPill.tsx`):**
   - `Chip.tsx`: Added hairline borders (`border-input-border bg-card` for Android glass fallback, `border-border` for standard unselected pills, `border-transparent` when selected for zero layout shift).
   - `Toolbar.android.tsx`: Flattened `--color-grouped-card` and `--color-foreground` over `--color-screen` via `flattenThemeColor` before passing to Jetpack Compose `HorizontalFloatingToolbar`.
   - `SegmentedControl.tsx`: Added `1px` `--color-border` track rim and `hairlineWidth` `--color-input-border` active thumb rim so Dark-mode tracks remain visible on `--color-screen`.
   - `Notice.tsx`: Enabled `GlassSurface` for default floating notices on Android while preserving existing iOS behavior for floating danger notices.
   - `AndroidAnchoredMenu.tsx`: Updated keyboard-preserving inline menu container to `12 * scale` rounded corners + `border-input-border`.
   - `ControlPill.tsx`: Added `border-border` on resting `bg-subtle` pills.

## Independent Review (`codex` / `gpt-6.1-terra`, `reasoningEffort: "xhigh"`)
- **Round 1 (`thr_696c781d4d6461989ed3f68c4c5be2ef`):** **0 P0/P1 findings.**
- Addressed all actionable P2 suggestions:
  - Android API 24–27 gentle `elevation: 2` fallback (`androidSupportsBoxShadow`).
  - Variant-prefixed `bg-*` handling (`android:bg-*`, `dark:bg-*`) in `hasExplicitBackgroundClass`.
  - Explicit guard against package-root `@tabler/icons-react-native` imports in `AppSymbol.test.tsx`.
  - Preserved existing iOS floating danger `Notice` rendering.

## Verification Proofs
- **Red-first tests:**
  - `AppSymbol.test.tsx`: failed RED before fix (30 unmapped SF Symbols); passes GREEN (3/3) after fix.
  - `GlassSurface.android.test.tsx`: failed RED before fix (7/8 failed); passes GREEN (9/9) after fix.
- **Fresh verification gates:**
  - `pnpm --filter @goat/mobile typecheck` -> PASS (exit 0)
  - `pnpm --filter @goat/mobile exec vp test run src/components/ui/ src/colorClassCoverage.test.ts src/lib/mobileTheme.test.ts src/lib/mobileThemeVariables.test.ts src/lib/nativeTheme.test.ts src/lib/materialYouTheme.test.ts` -> PASS (15 test files, 92 tests)
  - `pnpm --filter @goat/mobile exec vp test run src/features/workspace/WorkspaceTabHeader.test.tsx src/features/home/HomeSyncIndicator.test.tsx src/features/threads/DraftThreadHeader.test.tsx src/features/threads/ComposerStatusBanners.test.tsx` -> PASS (4 test files, 34 tests)
  - `pnpm check:ratchets` -> PASS (all 25 ratchets green)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)
- **Active Emulator & Simulator Verification:**
  - Android 15 Emulator (`emulator-5554`, `goat-dev`, API 35, Metro port `8083`, serialized via `/tmp/goat2-android-emu.lock`): verified live boot past splash screen with 0 JS/AndroidRuntime errors in Light & Dark modes across Home/Threads, Settings, and Appearance screens.
  - iOS Simulator (`GOAT Dev iPhone`, Hermes dev client on Metro port `8083`): verified live boot past splash screen into live UI with 0 JS errors (`ios-sim-exact-head.png`).
- **NOT RUN:** Full 818-file `@goat/mobile` test suite (`pnpm --filter @goat/mobile test`, cancelled after 48/818 files / 1,113 passing tests to keep owner host responsive); Android Gradle native build (prohibited for pure TS/JS Lane A2 — reused Lane A1 dev-client APK).
