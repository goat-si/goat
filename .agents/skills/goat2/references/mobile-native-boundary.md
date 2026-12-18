# Mobile RN <-> Native Hybrid Architecture Guardrails

Canonical boundary rules for `apps/mobile/` (Expo 58, React Native 0.88 Fabric, `react-native-screens` v5).
Companion to [DESIGN.md](../../../../DESIGN.md) §10.2, [design-system.md](design-system.md), and
[test-goat-mobile](../../test-goat-mobile/SKILL.md). Every agent or developer changing a mobile header, tab,
rail, layout, scroll container, sheet, keyboard flow, or native module reads this file first so regressions
like `IMG_0001` (mixed coordinate frames / half-width iPad capsule) and `IMG_3434` (ownerless top space hidden
under a native iOS V5 header) cannot recur.

## Core Law

**Split by vertical feature/surface ownership, never by horizontal layer.** Never draw chrome natively while
guessing geometry, safe-area insets, or clearance in RN. Every screen edge, coordinate frame, gesture region,
navigation transition, and IME/scroll anchor has **exactly ONE owner**.

## 5 Mandatory Pre-Flight Questions

Answer all five before editing any mobile header, tab, layout, scroll view, sheet, keyboard handler, or native module:

1. **Header owner:** Who draws the header? (`iOS UIKit` / `Android pinned AppBar/Compose` — every route uses one fixed native header per `DESIGN.md` §10.2; `RN inline` applies only to deliberate non-route subviews or embedded panes — exactly 1.)
2. **First body pixel (`y`):** Who determines where the first body pixel starts across **normal, loading, empty, error, and denied** states? (`automatic` scroll inset / measured fixed inset / deliberate no-header surface — exactly 1.)
3. **Bottom & keyboard axis:** Who owns scroll clearance, keyboard avoidance, and bottom tab/dock clearance with zero double-counting?
4. **Non-glass, legacy OS & hardware fallbacks:** What happens on iOS 18–25, Android API 24–29 & 35–36, foldable tabletop/book hinges, landscape cutouts, narrow host widths (`<318pt`), and native Swift/Kotlin/XML tokens & icons?
5. **Cancellation & fallback recovery:** Who restores state when a native swipe/dismiss gesture cancels mid-flight, or when a native module/view is unavailable and falls back to RN?

---

## 15-Module Ownership Ledger (`apps/mobile/modules/*`)

Verified at `origin/goat2` (`c004b72b986` / `50edc027577` / `f1705a93bbe`): **13 Expo modules** + **1 Fabric Codegen module** + **1 Android XML resource stub**.

| Module | Kind | Platforms | Vertical Ownership & Boundary Notes |
|---|---|---|---|
| `goat-agent-notifications` | Expo module | Android | Native Android notification channels and agent alert actions. |
| `goat-android-updater` | Expo module | Android | In-app APK update download/install handoff. |
| `goat-bot-roster` | Expo module | iOS, Android | Native bot roster list view, avatar/SVG rendering, selection events. |
| `goat-composer-editor` | Expo module | iOS, Android | Native text/IME composer input, revisioned document state, mention/paste hooks. |
| `goat-highlights` | Expo module | iOS, Android | Native C/wasm2c syntax highlighter (`Vendor/highlights`). |
| `goat-native-controls` | Expo module | iOS, Android | Native chrome & system bridge: iOS `SidebarTabBar`, `ScrollEdgeBleed`, `LayoutMetricsView`, `SegmentedControlView`, `ImageViewerController`, media/file presentation, keyboard commands, quiesce/live audio, `PenShell`; Android `GoatWorkspaceNavigation` (Compose rail/bar), `GoatFoldPosture`, `GoatSecretInput`, `GoatMemoryPressure`, `PenShell`. |
| `goat-pen` | Expo module | iOS, Android | Legacy Go `GoatPen.xcframework` / AAR transport + Apple Sign-In (`GoatPenAppleSignInModule`). |
| `goat-pen-rs` | Expo module | iOS, Android | Rust Pen transport + `GoatConversationCacheModule` (target single Pen backend per service). |
| `goat-review-diff` | Expo module | iOS, Android | Native code review diff renderer, hunk layout, and line-tap interaction. |
| `goat-terminal` | Expo module | iOS, Android | Native `libghostty` (`GhosttyKit.xcframework`) terminal surface, hardware key map, resize convergence. |
| `goat-thread-feed` | Expo module | iOS, Android | Native thread/bot timeline collection view, markdown/math cells, text selection, WebView pool. |
| `goat-watch-bridge` | Expo module | iOS | Apple Watch connectivity queue bridge. |
| `goat-widget-expiry` | Expo module | Android | Android home-screen widget expiry scheduler. |
| `goat-source-text` | RN Fabric Codegen | iOS only | `GoatSourceText` / `GoatSourceTextRun` Fabric shadow nodes (`react-native.config.js`; RN fallback on Android). |
| `goat-subscription-widget` | Android XML only | Android | Contains only `android/src/main/res/values{,-v32}/bools.xml` (no `expo-module.config.json` or Kotlin/Gradle code — verify packaging before counting as an active native module). |

### Key Navigation & Layout Hybrid Bridges (`apps/mobile/src/`)

| File | Owned Boundary |
|---|---|
| `Stack.tsx` | Root stack route registry, presentation options, error boundary, workspace shell wiring. |
| `native/createV5StackNavigator.ios.tsx` | iOS `react-native-screens` v5 stack host, modal envelope, native pop reconciliation. |
| `features/layout/createWorkspaceStackNavigator.{ios,android}.tsx` | Split/overlay workspace stack projection (`Split` columns on iOS 26+; column renderer on Android). |
| `native/NativeColumnContent.ios.tsx` | Per-column `SafeAreaProvider`, `NativeLayoutObserver`, `HeaderHeightContext`, `<Activity>` visibility gating. |
| `native/V5StackHeader.ios.tsx` | iOS v5 native `Stack.HeaderConfig` bridge, menus, search bar, pre-26 opaque vs 26+ glass styling. |
| `components/ui/AppBar.{tsx,android.tsx}` | Unified cross-platform fixed header contract (iOS native stack options; Android pinned `AndroidScreenHeader` + hardware back). |
| `features/workspace/WorkspaceNativeTabs.ios.tsx` | iOS native `Tabs.Host` workspace tab shell (`Split` columns are gated by OS/device in `createWorkspaceStackNavigator.ios.tsx`, never swapped on viewport width resize). |
| `features/workspace/WorkspaceSidebarTabs.ios.tsx` | Native `GoatNativeControls/SidebarTabBar` bridge for iPad/pre-26 floating capsule bar. |
| `features/workspace/WorkspaceMuseDock.tsx` | RN compact dock fallback (phone / non-native tab modes) with Reanimated gesture tracking. |
| `features/workspace/AndroidWorkspaceNavigation.android.tsx` | Compose `GoatWorkspaceNavigation` bridge (`72dp` expanded / `52dp` compact rail & bottom bar, badge & color tokens). |
| `features/layout/AdaptiveWorkspaceLayout.tsx` | Window/pane/hinge geometry derivation (`deriveLayout`, `alignListPaneToHinge`, pane widths). |
| `components/ui/Sheet.{tsx,android.tsx}` | Native `FormSheet` host (iOS nested `ScreenStack` + `NativeHeader`; Android `flex-col-reverse` so Material drags hit the first scroll view). |
| `native/NativeScrollViewMarker.tsx` | Sole sanctioned `ScrollViewMarker` + `ScrollEdgeBleed` wrapper registering a screen's scroll view with its iOS native header. |

---

## Failure-Mode Taxonomy (`F1`–`F10`)

| ID | Failure Mode | Root Mechanism & Canonical Examples |
|---|---|---|
| **F1** | **Top space ownerless** | Sibling native iOS V5 header over a raw `ScrollView` without `contentInsetAdjustmentBehavior="automatic"` + `NativeScrollViewMarker`, or a fixed non-scrolling body (loading/empty/error/denied) lacking measured header overlap (`IMG_3434`). Also RNS view flattening (`collapsable !== false`) hiding the scroll view from UIKit's `subviews[0]` lookup (`rns#3954`). |
| **F2** | **Double-reserved space** | Mixing `automatic` inset adjustment with manual `useHeaderHeight()` padding or wrapping an opaque iOS 26+ header body in `SafeAreaView` (`edges={['top']}`) (`expo#51756`, `rns#4757`, `rns#3231`). |
| **F3** | **Mixed coordinate frames** | Positioning a child using window metrics (`useWindowDimensions`, `DisplayFeature.bounds`) inside a column-local parent without a single conversion boundary (`IMG_0001`: iPad JS-split bar pinned to `listPaneWidth` inside the right pane; Android `DisplayFeature.bounds` vs `getLocationInWindow`). |
| **F4** | **Split bottom chrome / composer / keyboard math** | Adding `safeArea.bottom` + tab/dock height + keyboard height across separate components, or driving keyboard transitions across the JS thread (`scheduleOnUI` desync; `Bluesky#12033`, `rns#3647`, `rns#5308`). Keep one screen-level bottom clearance owner. |
| **F5** | **OS-version API divergence** | Assuming iOS 26 Liquid Glass or Android API 35 edge-to-edge behavior across older/newer OS versions (see matrices below). Never gate header top-clearance on Liquid Glass availability alone. |
| **F6** | **Native default design leakage** | Untinted UIKit controls or `.systemBlue` leaking past Recessed Precision tokens; stray AI-slop/mismatched icons in Swift/Kotlin/XML (`"sparkles"`, or Android vector drawables like `goat_bots.xml` drifting from canonical bot-head geometry); narrow-host button shrink below `44pt` (`GoatSidebarTabBarView.swift` drops below `44pt` when host width `<318pt` for 5 tabs + Compose: `24 + 62 + 12 + 5*44 = 318`). |
| **F7** | **Dual navigation state transitions** | Both TS navigation and UIKit/Android back-stack commit the same pop/dismiss, or swapping between native and JS navigators on viewport-width resize (destroying route/scroll state). TS owns logical route; native owns transition/swipe completion. |
| **F8** | **Native <-> RN feed switch losing scroll anchor** | Switching between native `goat-thread-feed` and RN fallback (or re-filtering rows) without carrying `{ rowId, relativeOffset, pinnedToEnd }`. |
| **F9** | **Async / Fabric / React-Compiler races** | Frame-1 `useHeaderHeight()` seeded with stale iOS 18 defaults (`rns#3377`); out-of-order IME/composer document revision events; Fabric view recycling restoring stale scroll props. |
| **F10** | **Build-time native capability mismatch** | Conflating native module registration (`requireOptionalNativeModule` present) with runtime OS/feature availability (`isGlassEffectAPIAvailable()` / `isLiquidGlassAvailable()` / `NATIVE_LIQUID_GLASS_SUPPORTED`, `supportsWorkspaceColumns`), or omitting an explicit RN fallback contract when a native view is absent. |

---

## Platform & OS Compatibility Matrices (`F5`)

### iOS 18–27 Matrix

| iOS Range | Native Chrome & Inset Behavior | Required Guardrail |
|---|---|---|
| **iOS 18–25** | Non-glass opaque capsule/bar; no Liquid Glass APIs; `UIDesignRequiresCompatibility` removed in iOS 27 (do not depend on it). | Provide full Recessed Precision opaque styling (`bg-sheet-solid`, neutral ink, zero `.systemBlue`, `translucent={false}` on sheets/headers); keep `automatic` scroll inset or measured top overlap independent of glass. |
| **iOS 26+** | Liquid Glass active; UIKit extends content (`UIRectEdgeAll`) beneath opaque and translucent headers alike. | Gate glass visuals strictly on `NATIVE_LIQUID_GLASS_SUPPORTED` (`apps/mobile/src/native/native-glass.ts`, backed by `expo-glass-effect` `isGlassEffectAPIAvailable()` + `LEGACY_PRE_IOS26_PREVIEW` override; upstream also exposes `isLiquidGlassAvailable()`), **never** `Platform.OS === 'ios'`. **Never** gate top-inset clearance on Liquid Glass availability alone. |
| **iOS 27+** | Introduces `safeAreaAdjustment` semantics and drops compatibility opt-out flags. | Use dual compile-time SDK (`#if compiler` / `#available`) + runtime capability guards; never assume iOS 26 layout constants remain unchanged. |

### Android API 24–36, Compose + Fabric & Foldables Matrix

| Android Surface / API | Platform Behavior | Required Guardrail |
|---|---|---|
| **API 24–25** | Cannot render dark system navigation-bar icons (icons remain always-light); light nav bars would wash out icons. | Keep dark Recessed Precision nav bar (`RECESSED_DARK_NAV_BAR_COLOR`, `lightNavigationBar = false` in `GoatNativeControlsModule.kt`) so always-light nav icons stay legible. |
| **API 26–28** | Light nav bar with dark icons (`isAppearanceLightNavigationBars`) added at API 26; display cutout `SHORT_EDGES` added at API 28; RN `OutsetBoxShadowDrawable` requires API 28+ (`androidSupportsBoxShadow`). | Apply themed light/dark nav bar styling from API 26+; guard box-shadow and cutout APIs at API 28 with hairline border fallback below API 28. |
| **API 29** | WindowInsets dispatch differs on pre-R roots when children return `CONSUMED`. | Call `ViewGroupCompat.installCompatInsetsDispatch(root)` before any view consumes insets. |
| **API 30–34** | `LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS` available; explicit edge-to-edge opt-in. | Uniformly handle `WindowInsetsCompat` across status, nav, cutout, and IME bars. |
| **API 35–36** | Edge-to-edge mandatory (API 35); `windowOptOutEdgeToEdgeEnforcement` ignored on API 36. | Treat every screen as edge-to-edge by default; zero reliance on opt-out flags. |
| **Compose Foundation 1.9+ + Fabric** | `AbstractComposeView.consumeWindowInsets` default flipped to **`false`** in Compose Foundation 1.9+. Meanwhile, `react-native-safe-area-context` **ignores parent `CONSUMED`** and computes insets from the view's physical overlap with root window insets (`SafeAreaUtils.kt`). | 1) Set `consumeWindowInsets` explicitly on every `AbstractComposeView`. 2) Seat RN views physically clear of native rails (never overlap a Compose rail expecting `CONSUMED` to zero RN insets). 3) Pass `Scaffold(contentWindowInsets = WindowInsets(0))` (or `windowInsets = WindowInsets(0)`) whenever nesting Compose inside already-padded RN views. |
| **Foldables & Cutouts** | Tabletop (`HALF_OPENED + HORIZONTAL`), book fold (`VERTICAL`), and landscape display cutouts shift usable bounds dynamically. | **Shipped GOAT layout:** `GoatFoldPostureModule.kt` emits window-dp `feature` bounds (plus legacy vertical `x`); `AdaptiveWorkspaceLayout` keeps wide tabletop (`841×717`) on the adaptive rail (`72dp`/`52dp`) while placing detail content above the horizontal fold (`deriveDetailFrame`), and splits book/dual-screen panes around separating vertical hinges (`alignListPaneToHinge`). **Compact tabletop / Compose adaptive rule:** drop rail to a bottom bar only when compact/short-height tabletop cannot host a side rail (Compose M3 `HingePolicy.AvoidSeparating` pattern for book folds); apply `WindowInsets.safeDrawing.only(Vertical + Start)` for landscape side cutouts and convert `DisplayFeature.bounds` against `getLocationInWindow` at one boundary. |

---

## 10 Mandatory Non-Mixing Rules (`MNB-01`–`MNB-10`) & CI Verification Floor

| Rule | Binding Requirement | Verification Floor |
|---|---|---|
| **MNB-01** | **One header per route** — no duplicate native+RN headers, no missing headers, zero scrolling-away back buttons inside scroll views (RN inline / headerless layouts are restricted to deliberate non-route subviews or full-bleed media modals). | Route/header unit tests + resting screenshot check. |
| **MNB-02** | **One top-inset owner per route across ALL states** — normal, loading, empty, error, and denied states must use the same single owner (`NativeScrollViewMarker` + explicit `contentInsetAdjustmentBehavior="automatic"` on the scroll child, or measured fixed inset). | State-matrix tests covering non-scroll fallback views; zero clipped first pixels. |
| **MNB-03** | **Never gate header-overlap clearance on Liquid Glass availability alone** — `NATIVE_LIQUID_GLASS_SUPPORTED` / `isLiquidGlassAvailable()` selects material, never whether top clearance exists. | Unit test both `glass=true` and `glass=false` branches. |
| **MNB-04** | **Explicit coordinate frame (`window` / `column` / `content`)** with a single named conversion boundary; never mix frames inside one layout expression. | Pure layout unit tests (`AdaptiveWorkspaceLayout`, hinge/column math). |
| **MNB-05** | **Mutually exclusive tab/rail/dock per mode** + real `>= 44×44pt` (iOS) / `>= 48×48dp` (Android) touch targets (including `<318pt` narrow hosts). | Mode exclusivity tests + layout width boundary tests. |
| **MNB-06** | **Never double-add keyboard + composer + safe-area on the same axis** — one screen-level bottom clearance owner; keep interactive keyboard tracking off the JS thread. | Keyboard open/close + dock clearance unit tests. |
| **MNB-07** | **Single transition commit per user action** — TS owns logical route, native owns transition/swipe completion. Gate native shell modes (`Split` columns / native tabs vs fallback) by **device + OS**, never swap navigators on viewport width resize. | Navigator reconciliation & cancel-swipe recovery tests. |
| **MNB-08** | **Preserve scroll anchor & IME document revision** (`{ rowId, relativeOffset, pinnedToEnd }`, monotonic composer revision) across Native <-> RN handoffs. | Contract tests in `goat-thread-feed` and `goat-composer-editor`. |
| **MNB-09** | **Design-token & icon coverage across TS, Swift, Kotlin, and XML** — zero `.systemBlue`, zero `"sparkles"`, zero drifted Android drawables (`goat_bots.xml` locked by `androidNativeDrawables.android.test.ts`; extend `colorClassCoverage.test.ts` beyond TS+Swift to cover Kotlin/XML tokens). | `colorClassCoverage.test.ts`, `androidNativeDrawables.android.test.ts`, `pnpm check:ratchets`. |
| **MNB-10** | **Never approve boundary changes on single-OS or `SafeArea = 0` mocks alone** — require OS-branch tests (`iOS <=25` & `26+`; Android API/inset branches) and **untouched resting `y = 0`** Release Hermes simulator evidence keyed to the exact PR HEAD SHA. | OS-branch `vp test` (`pnpm --filter @goat/mobile test`) + Tier 4 Release Hermes screenshot (`scripts/pr-evidence-upload.sh`). |

---

## Tier 0–3 Native Porting Roadmap

Decide whether a surface belongs in Native or RN by tier — never port piecemeal across a horizontal seam:

- **Tier 0 — CI & Contract Enforcement:** Permanently enforce `MNB-01`–`MNB-10` via unit tests, `colorClassCoverage.test.ts`, `pnpm check:ratchets`, and resting `y = 0` simulator proof.
- **Tier 1 — Immediate Single-Ownership Consolidation:**
  1. Header <-> body top-inset contract (including loading/empty/error/denied states and `NativeScrollViewMarker` + `collapsable={false}`).
  2. Navigation shell transitions (single commit owner; device+OS gating).
  3. Tab / Rail / Dock single owner per mode (zero dual bottom chrome).
  4. Composer & IME native ownership (`goat-composer-editor` revisioned state).
  5. Thread / Bot Feed scroll + anchor + Rust reducer (`goat-thread-feed` + `goat-pen-rs` cache).
  6. Platform Sheets & gestures (`Sheet.{tsx,android.tsx}` `FormSheet` ownership).
  7. Single Pen backend per service (consolidate `goat-pen-rs` vs legacy `goat-pen`, zero split service ownership).
- **Tier 2 — Measure First (`p95` frame time, memory, bridge bytes), Then Selectively Port:**
  - Streaming Markdown (Rust incremental parse + native text layout)
  - Large Artifact / file body renderer
  - Android large source viewer (parity with iOS `goat-source-text`)
  - Diff & BotRoster incremental delta updates (avoid full-snapshot bridge serialization)
  - Android native search bar
  - OS QuickLook / media preview
- **Tier 3 — Keep Permanently in RN / TypeScript:**
  - Settings & forms, model / branch / project / schedule pickers, onboarding & checklists
  - Artifact metadata / versions / pin / share chrome
  - Inbox & Library filtering / policy logic
  - Compact `WorkspaceMuseDock`
  - Standard loading / error / empty / denied views (mounted inside a Tier 1 top-inset-owning body container)
- **Long-Term Full-Native Criterion:** Only consider a full Swift/Kotlin UI rewrite **after** `goat-pen-rs` absorbs 100% of headless state/sync **and** platform-specific UI polish demonstrably outweighs cross-platform OTA velocity.

---

## Primary-Source Industry References

- **`react-native-screens` v5 & `ScrollViewMarker`:** UIKit `subviews[0]` flattening (`rns#3954`), opaque iOS 26 header inset behavior (`rns#4757`, `rns#3231`), frame-1 `useHeaderHeight()` seed (`rns#3377`), keyboard/bottom sync (`rns#3647`, `rns#5308`).
- **Expo SDK 54–58:** `expo-glass-effect` (`isLiquidGlassAvailable()` / `isGlassEffectAPIAvailable()`), opaque header safe-area double-counting (`expo#51756`), Expo Modules JSI/view contracts.
- **Discord Android (`FastestList`):** Vertical native list ownership with incremental native updates instead of JS-driven row reconciliation.
- **Bluesky Social App:** Native sheet presentation, device+OS-gated native tabs, avoiding JS-thread `scheduleOnUI` keyboard desync (`Bluesky#12033`).
- **Software Mansion / Gobi:** Fabric shadow-node & `react-native-screens` v5 architecture boundaries and view-recycling hazards.
- **Shopify ("Back to Native" / FlashList lessons):** Measure bridge serialization and frame `p95` before porting; avoid half-native horizontal splits.
- **Linear (iOS 26 Liquid Glass):** Strict separation of optical glass material from structural layout/inset invariants with clean opaque pre-26 fallbacks.
- **Android Edge-to-Edge (API 24–36) & Jetpack Compose Foundation 1.9+:** Mandatory edge-to-edge (API 35–36), `ViewGroupCompat.installCompatInsetsDispatch` (API 29), `AbstractComposeView.consumeWindowInsets` default flip to `false` (Compose 1.9+), `react-native-safe-area-context` physical overlap model, and `WindowInfoTracker` / `FoldingFeature` hinge policies.
