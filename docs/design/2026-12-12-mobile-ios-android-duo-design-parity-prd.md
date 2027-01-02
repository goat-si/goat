# Stage 3 PRD — Cross-Platform Mobile Design Parity (iPhone, Android, Galaxy Z Fold & iPhone Duo)

> **Status 2027-01-02:** Historical: the React Native app this PRD changes was retired on 2026-12-23 (tag `archive-rn-mobile-legacy-20261223`), so the source paths below are in that archive. The phone apps are now `apps/mobile-ios` and `apps/mobile-android`.

## 1. Objective & Classification
- **Class**: C3 (crosses shared layout geometry, theme runtime variables, Android/iOS header contracts, composer chrome, and cross-OS typography/touch floors; zero persisted state or wire-protocol changes).
- **Base Stack**: `perf/android-oneui-foldable-opt` (PR #5330, `137aaed8a2e`).
- **North Star**: Keep each OS's authentic native primitives (UIKit / Liquid Glass on iOS & iPhone Duo; Jetpack Compose / Material 3 on Android & Galaxy Z Fold) while unifying adaptive proportions, 3-tier Layered Neutral surface hierarchy, header density/overflow behavior, composer chrome scale, monospace typography, and touch-target accessibility floors across:
  1. Compact phones (`~360–412dp` Android, `390×844pt` iPhone, `~344–466` foldable cover displays)
  2. Unfolded foldables (`600–839dp` Galaxy Z Fold4–8 & `669×951` / `951×669` iPhone Duo)
  3. Large tablets (`>= 840dp` iPad & Android tablets)

## 2. Four-Layer Vertical Wiring Table
| Layer | Files / Symbols | Contract Change |
|---|---|---|
| **Core / Tokens** | `apps/mobile/src/lib/layout.ts`, `apps/mobile/src/lib/designTokens.ts`, `apps/mobile/src/lib/mobileThemeVariables.ts`, `apps/mobile/src/features/goat-bot/goatBotComposerInsets.ts`, `apps/mobile/src/features/threads/thread-list-v2-row-appearance.ts` | Single explicit `horizontalSafeArea` coordinate basis on Android (`usableWidth = width - horizontalSafeArea`), `DUO_PORTRAIT_SIDEBAR_WIDTH = 300`, landscape Duo `usableWidth` sizing (preserving reserved `.division` precedence), `ANDROID_READING_MAX_WIDTH = 760`, `MOBILE_COMPOSER` tokens, Android dark default/fallback `--color-header` recessed `#141414` (keeping Material You dynamic tonal roles intact), Duo Bot bottom-padding contract, cross-OS `Platform.select({ ios: "Menlo", default: "monospace" })` |
| **Contracts / Layout** | `apps/mobile/src/features/layout/AdaptiveWorkspaceLayout.tsx`, `apps/mobile/src/components/ui/headerMenu.android.ts`, `apps/mobile/src/components/ui/AndroidScreenHeader.tsx`, `apps/mobile/src/components/ui/AppBar.android.tsx` | Pass Android `safeAreaInsets.left + safeAreaInsets.right` as `horizontalSafeArea` into `deriveLayout` and reuse the exact same `usableViewportWidth` for `compactAndroidRail`, `shouldObserveSplitKeyboard` (`< 840dp` foldables only), and `alignListPaneToHinge`; 3-tier Android header action budget accounting for chrome/width/font-scale and namespaced overflow merge into a single trailing `ellipsis` menu |
| **UI Surfaces** | `apps/mobile/src/features/threads/ThreadComposer.tsx`, `apps/mobile/src/features/goat-bot/GoatBotComposer.tsx`, `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx`, `apps/mobile/src/features/threads/ComposerSurface.tsx`, `apps/mobile/src/features/threads/ThreadNavigationSidebar.tsx`, `apps/mobile/src/features/layout/WorkspaceEmptyDetail.tsx`, `apps/mobile/src/features/workspace/WorkspaceMuseDock.tsx`, `apps/mobile/src/features/threads/thread-list-v2-section.tsx`, `apps/mobile/src/features/threads/thread-list-v2-items.tsx`, `apps/mobile/src/features/threads/ThreadListBotsFold.tsx`, `apps/mobile/src/features/threads/MobileComputerUseEmergencyStop.tsx` | Fix portrait Duo dictation-toolbar `size` omission in `ThreadComposer`, wire `useSidebarWorkspaceTabs() === "picker"` + `useDuoBottomBarInset()` + `MOBILE_COMPOSER` into `GoatBotScreen`/`GoatBotComposer`, add subtle L3 elevation on Android `ComposerSurface`, restore 6px horizontal inset in Android sidebar list, align `WorkspaceEmptyDetail` `bg-screen` + copy, enforce >=44pt iOS / >=48dp Android interactive bounds across disclosure/retry/fold/dock/emergency-stop controls |
| **Verification / Dogfooding** | `layout.test.ts`, `mobileThemeVariables.test.ts`, `android-workspace-navigation-colors.test.ts`, `mobileTheme.test.ts`, `materialYouTheme.test.ts`, `headerMenu.android.test.ts` (new), `AndroidScreenHeader.android.test.tsx`, `goatBotComposerInsets.test.ts`, `WorkspaceMuseDock.test.tsx`, `reactCompilerCoverage.test.ts`, `colorClassCoverage.test.ts`, `platformExportsCoverage.test.ts` + live `GOAT Dev iPhone` & physical Galaxy Z Fold4 screenshots | Full form-factor & nonzero-cutout matrix, dark luminance order (default + Material You fallback vs dynamic), overflow namespace/dispatch/tier tests, Duo bot inset tests, touch-floor tests, React Compiler 0 bailouts, ratchet <=1000 lines, live iOS + Android screenshots |

## 3. Detailed Cycle Breakdown

### Cycle 1 — Unified Foldable / iPhone Duo Geometry & Layered Neutral Surface Hierarchy
1. **Single Effective-Width Coordinate Basis on Android & Foldable/Duo Geometry (`apps/mobile/src/lib/layout.ts`, `AdaptiveWorkspaceLayout.tsx`)**:
   - Add an optional `horizontalSafeArea?: number` input to `deriveLayout()`. Compute:
     `const resolvedHorizontalSafeArea = metrics ? metrics.safeArea.left + metrics.safeArea.right : Math.max(0, input.horizontalSafeArea ?? 0);`
     `const usableWidth = Math.max(0, width - resolvedHorizontalSafeArea);`
   - In `AdaptiveWorkspaceLayout.tsx`, compute one authoritative `horizontalSafeArea`:
     - On iOS with `nativeMetrics`: `(nativeMetrics.safeArea.left ?? 0) + (nativeMetrics.safeArea.right ?? 0)` (unchanged).
     - On Android (where `nativeMetrics` is `null` and `useWindowDimensions().width` spans edge-to-edge under display cutouts): `safeAreaInsets.left + safeAreaInsets.right`.
   - Pass `horizontalSafeArea` into `deriveLayout()` and use `usableViewportWidth = Math.max(0, viewportWidth - horizontalSafeArea)` consistently for:
     - `compactAndroidRail = Platform.OS === "android" && usableViewportWidth < ANDROID_LARGE_TABLET_MIN_WIDTH` (`840dp`)
     - `shouldObserveSplitKeyboard = Platform.OS === "android" && baseLayout.usesSplitView && compactAndroidRail && composerEditing` (scoping keyboard sidebar collapse to `< 840dp` foldables; large `>= 840dp` tablets keep persistent sidebar like iPad)
     - `alignListPaneToHinge({ ..., viewportWidth, leftInset: safeAreaInsets.left, rightInset: safeAreaInsets.right })`: keep `hinge.x` and `listPaneWidth = hinge.x - leadingWidth` in the **measured root coordinate system** (matching `AndroidHingeObserver` and the rendered un-inset row so `leadingWidth + listPaneWidth === hinge.x` and `leadingWidth + listPaneWidth + hinge.width === hinge.x + hinge.width` always align pixel-exact on the physical crease!). Use `rightInset` (and `leftInset` when `leadingWidth === 0`) strictly for the usable-space eligibility check (`viewportWidth - rightInset - hinge.x - hinge.width >= SPLIT_DETAIL_MIN_WIDTH` and `hinge.x - Math.max(leadingWidth, leftInset) >= minSidebarWidth`).
   - Note: keep `AdaptiveWorkspaceLayout.tsx <= 1000` lines (currently 984 lines; keep edits <= +8 lines or move helper expressions into `android-split-helpers.tsx`).
   - **iPhone Duo Portrait & Landscape Geometry (`layout.ts`)**:
     - Tighten `DUO_PORTRAIT_SIDEBAR_WIDTH` from `350` to `300` so portrait unfolded Duo (`669×951`, absent a qualifying `.division` region which continues to take precedence) uses a balanced `300pt` overlay sidebar matching the `280pt` `WorkspaceSidebarTabs` pill with symmetrical 10pt margins.
     - Compute landscape Duo (`951×669`, `verticalBarEdge: "right"`, `safeArea.right: 84`, `usableWidth: 867`) sidebar width from `usableWidth` (`Math.round(usableWidth * 0.32) = 277`, clamped to `SPLIT_SIDEBAR_MIN_WIDTH = 280` instead of `304`), preserving `.division` precedence whenever a qualifying division exists.
     - Raise `ANDROID_READING_MAX_WIDTH` from `640` to `760`.
   - **Android Sidebar Pill Margin (`ThreadNavigationSidebar.tsx`)**:
     - Replace `Platform.OS === "android" ? { paddingHorizontal: 0 } : null` with `Platform.OS === "android" ? { paddingHorizontal: 6 } : null` (0 net lines added; keeps `ThreadNavigationSidebar.tsx` at 996 lines <= 1000) so selected `12px`-radius pills have clean margin inside `204–212dp` foldable sidebar cards.
   - **Tests (`layout.test.ts`)**: Cover compact phone (`390×844`, `360×800`), foldable cover (`344×882`, `466×678`), Z Fold4–8 (`600–829dp`), Android cutout boundary (`width: 840, horizontalSafeArea: 20` -> `usableWidth: 820 < 840` compact foldable vs `width: 860, horizontalSafeArea: 20` -> `840` large tablet), physical hinge alignment assertions verifying `leadingWidth + listPaneWidth === hinge.x` and usable detail >= `320dp` under nonzero left, right, and asymmetric insets, iPhone Duo portrait (`669×951` -> `300pt`), Duo portrait/landscape with qualifying `.division` region (precedence preserved), Duo landscape (`951×669`, `safeArea.right: 84` -> `280pt`), and large tablets (`>= 840dp`).

2. **3-Tier Layered Neutral Dark Hierarchy (`apps/mobile/src/lib/mobileThemeVariables.ts`, `WorkspaceEmptyDetail.tsx`)**:
   - In `getMobileThemeRuntimeVariables`, for Android default/material-you fallback palette in `dark` appearance (`usesDefaultPalette && appearance === "dark"`), set `--color-header` to recessed `--color-drawer` (`rgba(20, 20, 20, 1)` / `#141414`) instead of `--color-row-hover` (`#262626`).
   - **Dynamic Material You Policy**: When Android system dynamic colors are active (`materialYouTheme.android.ts:113`), preserve Material 3 dynamic tonal roles (`surfaceContainerHigh`) rather than hardcoding static neutral hex values; the `#141414` recessed frame applies to default `goat-code` and the `material-you` fallback when dynamic palette is unavailable.
   - Update `mobileThemeVariables.test.ts` to assert dark `#141414` (`rgba(20, 20, 20, 1)`) and verify dark luminance order (`header < screen`) alongside existing `android-workspace-navigation-colors.test.ts`, `mobileTheme.test.ts`, and `materialYouTheme.test.ts` (dynamic vs fallback).
   - Update `WorkspaceEmptyDetail.tsx` to use `bg-screen` on both iOS and Android and unify copy to `"Choose a thread from the sidebar or start a new thread."`.

### Cycle 2 — Single Overflow Menu, Composer Chrome Parity, Monospace & Touch Floors
3. **Eliminate Double `more_vert` & Context-Aware Android Header Budget (`headerMenu.android.ts`, `AndroidScreenHeader.tsx`, `AppBar.android.tsx`)**:
   - Export `resolveAndroidHeaderDirectActionLimit(input: { width: number; hasLeading?: boolean; trailingSlotCount?: number; fontScale?: number })` in `headerMenu.android.ts` (and keep `splitAndroidHeaderActions(actions, widthOrOptions)` supporting both `boolean` and `{ width, hasLeading, trailingSlotCount, fontScale }`):
     - Compute effective width `effectiveWidth = width / Math.max(1, Math.min(fontScale ?? 1, 1.4)) - (hasLeading ? 48 : 0) - (trailingSlotCount ?? 0) * 48`.
     - Tier direct action count using `effectiveWidth` (so titles stay readable even when `actions.length <= 2` under tight chrome/large fonts):
       - `width >= 560` and `effectiveWidth >= 420`: up to `3` direct actions
       - `width >= 420` and `effectiveWidth >= 280`: up to `2` direct actions (covers unfolded Z Fold split detail `431–485dp` with back/sidebar + 1 trailing menu)
       - `effectiveWidth < 180`: up to `1` direct action (even when `actions.length === 2` under extra trailing menus or large fonts)
       - Otherwise (`< 420dp` phones and `345dp` hinge-aligned detail): `actions.length > 2 ? 1 : inline.length`.
   - **Disjoint Remapped Overflow Merge (`headerMenu.android.ts`, `AndroidScreenHeader.tsx`, `AppBar.android.tsx`)**:
     - Export pure helper `mergeAndroidHeaderOverflowMenu(overflowActions, menu)` that remaps **both** overflow actions (`o:<index>`) and all caller menu items recursively (`m:<seq>`) into completely disjoint generated IDs backed by a `Map<string, () => void>` dispatcher (so even an unrestricted caller item literally named `o:0` or containing nested subactions can NEVER collide with overflow items!).
     - Each overflow action maps to a `MenuAction` preserving `title` (`accessibilityLabel`), `subtitle`, `state: selected ? "on" : undefined`, and `attributes: { disabled: Boolean(disabled || loading), destructive: Boolean(destructive) }`, and its dispatch entry is omitted/guarded when `disabled || loading`. Caller items preserve nested group hierarchy, `selected`, `subtitle`, and `!item.disabled` dispatch guard.
     - In `AppBar.android.tsx`: merge into `overflowMenu` only when the **last** menu in `props.menus` has `icon === "ellipsis"` (preserving exact slot order of all non-ellipsis menus, any earlier menus, and `props.trailing`). `AppBar`'s inline search mode (`search?.mode === "inline"`) remains untouched.
     - In `AndroidScreenHeader.tsx`: seed `measuredWidth` from `settledContentWidth ?? (!props.embedded && !inFormSheet ? windowWidth : 0)` (preserving Frame-0 settled width without flash), update on `onLayout` only when width tier changes, and align title role to `headline` (18sp semibold).
   - **New Tests (`apps/mobile/src/components/ui/headerMenu.android.test.ts` + `AndroidScreenHeader.android.test.tsx`)**:
     - Test width boundaries `345` (hinge), `419`, `420`, `559`, `560`, `overflowOnly`, `fontScale: 1.4`, `trailingSlotCount`, and `actions.length === 2` under tight `effectiveWidth < 180`.
     - Test `mergeAndroidHeaderOverflowMenu` dispatch: caller items with conflicting IDs (`"0"`, `"o:0"`, nested subactions with `"o:0"`), `disabled` & `loading` guards, `destructive` & `selected` & `subtitle` preservation, zero/one/multiple `ellipsis` menus, and order preservation when a non-ellipsis menu follows an ellipsis menu.

4. **Unified Composer Chrome & Duo Bot Inset Contract (`designTokens.ts`, `ThreadComposer.tsx`, `GoatBotComposer.tsx`, `GoatBotScreen.tsx`, `goatBotComposerInsets.ts`, `ComposerSurface.tsx`)**:
   - Export `MOBILE_COMPOSER` in `designTokens.ts`:
     `regular: { borderRadius: 27, paddingVertical: 2 }`, `large: { borderRadius: 31, paddingVertical: 9 }`, `controlMinSize: { ios: 44, android: 48 }`.
   - Fix `ThreadComposer.tsx:1085-1107` to pass `size={hasSidebarTabBar ? "large" : "regular"}` on the dictation-toolbar Stop, Resume, and Send buttons.
   - Extend `goatBotComposerBottomPadding(input)` in `goatBotComposerInsets.ts` with optional `duoBottomBarInset?: number` and `hasSidebarTabBar?: boolean`:
     - If `input.floatingTabs`: `closed = COMPACT_WORKSPACE_DOCK_HEIGHT + input.bottomSafeArea + GOAT_BOT_COMPOSER_GAP` (unchanged).
     - Else if `input.duoBottomBarInset !== undefined`: `closed = Math.max(GOAT_BOT_COMPOSER_GAP, input.duoBottomBarInset - (input.hasSidebarTabBar ? 3 : 0))` (no double safe area; aligns with `ThreadDetailScreen.tsx:395-406`).
     - Else: `closed = Math.max(GOAT_BOT_COMPOSER_GAP, input.bottomSafeArea)`.
     - `open` remains `GOAT_BOT_COMPOSER_GAP` (`8`), preserving smooth keyboard closed/intermediate/open interpolation in `GoatBotScreen.tsx:223-227`.
   - In `GoatBotScreen.tsx`: read `const duoBottomBarInset = useDuoBottomBarInset();` and `const hasSidebarTabBar = useSidebarWorkspaceTabs() === "picker";`, pass both into `goatBotComposerBottomPadding` and `large={hasSidebarTabBar}` into `GoatBotComposer` (`MOBILE_COMPOSER.large` vs `MOBILE_COMPOSER.regular`).
   - Add unit tests in `goatBotComposerInsets.test.ts` covering closed/open keyboard, portrait picker (`=== "picker"`), folded/landscape Duo (`duoBottomBarInset: undefined`), sheets, and compact floating tabs.
   - On Android `ComposerSurface.tsx`, add subtle L3 floating elevation (`elevation: 2` on Android surface container) so the composer pill reads as a floating control in light and dark modes.

5. **Cross-OS Monospace & Measured Touch-Target Floors (`thread-list-v2-row-appearance.ts`, `thread-list-v2-section.tsx`, `thread-list-v2-items.tsx`, `ThreadListBotsFold.tsx`, `WorkspaceMuseDock.tsx`, `MobileComputerUseEmergencyStop.tsx`)**:
   - Update `THREAD_LIST_V2_MONO_FONT` to `Platform.select({ ios: "Menlo", default: "monospace" }) ?? "monospace"`.
   - Enforce explicit interactive floor sizing (`>= 44pt` iOS / `>= 48dp` Android in height, and `>= 44pt/48dp` width on pills) rather than relying solely on `hitSlop` over tiny text:
     - `ThreadListV2Section` disclosure `<Pressable>`: `min-h-[44px] android:min-h-[48px]` (tightening outer top margin so visual rhythm stays crisp without overlapping adjacent rows).
     - `ThreadListV2PendingRow` Retry `<Pressable>`: `min-h-[44px] android:min-h-[48px] min-w-[44px] android:min-w-[48px] items-center justify-center px-2.5` (explicit platform touch box inside the row's flex trailing slot, no overlap with neighboring swipe/row bounds).
     - `ThreadListBotsFold` rows: `min-h-[44px] android:min-h-[48px]`.
     - `WorkspaceMuseDock` composer pill: `min-h-[44px] android:min-h-[48px]`.
     - `MobileComputerUseEmergencyStop` Stop button: `min-h-[44px] android:min-h-[48px]` (`min-w-[64px]`).

## 4. Non-Goals / Preserved Invariants
- Preserve native platform idioms: UIKit Liquid Glass / `Split.Host` on iOS & iPhone Duo, Jetpack Compose / Material 3 on Android.
- Preserve iOS dark `mobileThemeVariables`, Material You dynamic tonal roles, and iPad `>= 840dp` split invariants.
- Keep `AdaptiveWorkspaceLayout.tsx <= 1000` lines and `ThreadNavigationSidebar.tsx <= 1000` lines (`mobile-file-lines-over-1000` ratchet `26 / 26`).
- Do not merge Stage 3 PR while `goat2` release freeze is active.
