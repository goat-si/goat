# Android Lane A4: Screen & Native Controls Parity

## Goal

Achieve GOAT 2 screen and interaction parity on Android across Home, Decisions/Inbox, GOAT Bot,
Fleet, Pairing/Connection, Settings, Browser/Terminal, and Android native controls
(`apps/mobile/modules/goat-native-controls/android`, `apps/mobile/modules/goat-terminal/android`,
and the Android modern `AlertDialog` / `PopupMenu` Expo config plugins), verified on an Android 15
emulator (Light and Dark modes, zero JS/fatal runtime errors) and an exact-head iOS Simulator boot.

## Baseline & Audit Evidence

- Starting base: `025fedd378b` on `origin/goat2` (2026-12-08); merged latest `origin/goat2` at
  `794b59cb699` into `goat2_android_a4_screens_controls` (`f6a1320a564`).
- Audit findings (inferred from reading code and observed on Android 15 emulator before fixes):
  1. `apps/mobile/plugins/withAndroidModernPopupMenu.cjs`: only set AppCompat popup text appearance
     attributes, omitting framework `android:textAppearanceLargePopupMenu`,
     `android:textAppearanceSmallPopupMenu`, and `android:textAppearancePopupMenuHeader` needed by
     `android.widget.PopupMenu`, hardcoded hex colors instead of reading Uniwind theme variables,
     and lacked a 1dp border stroke.
  2. `apps/mobile/plugins/withAndroidModernAlertDialog.cjs`: lacked a 1dp border stroke, dialog list
     item text color attributes, and monochrome `colorAccent` overrides.
  3. `apps/mobile/src/features/home/ThreadListToolbar.tsx` & `HomeHeader.android.tsx`: still rendered
     a legacy `"Open notes"` button inside the 4-tab workspace (`workspace !== null`) and had
     unlocalized Android filter menu strings.
  4. `apps/mobile/src/features/home/HomeScreen.tsx`: gated `<ThreadListFilters>` off on Android in
     the 4-tab workspace, preventing access to `MachinePill`, `FleetSwitcherSheet`, and the
     searchable `ProjectPickerSheet`.
  5. `apps/mobile/src/features/fleet/FleetSwitcherSheet.tsx` &
     `apps/mobile/src/features/home/ThreadListFilters.tsx`: Android sheets lacked
     `navigationBarTranslucent`, keyboard avoidance, and tap-outside backdrop dismissal.
  6. `apps/mobile/src/features/goat-bot/MobileBotCheckInForm.tsx`: Android `DateTimePicker` lacked
     `setPickingTime(false)` inside `onValueChange`, causing the picker to reopen on dismissal.
     `MobileSheetSafeArea.android.tsx`, `MobileBotTemplateSheet.tsx`, `MobileBotPackageSheet.tsx`,
     and `useMobileThreadFollowMenu.tsx` lacked Android keyboard avoidance, 48px touch targets, and
     edge-to-edge modal parity.
  7. `apps/mobile/src/features/settings/SettingsMicrophoneRouteScreen.tsx`: did not wrap views in
     `<SettingsScreen>`, leaving a legacy Material 2 ActionBar on Android.
  8. `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx`: used legacy
     `Menu` instead of `AndroidAnchoredMenu` + `AndroidHeaderIconButton` with localized Environment
     and Project submenus matching iOS (preserving single accessible button semantics from `#4573`).
  9. `apps/mobile/src/features/settings/components/SettingsLegalDocumentRouteScreen.tsx`,
     `SettingsFollowUpRouteScreen.tsx`, `memoryScreenParts.tsx`, `MemoryV2Screen.tsx`, and
     `apps/mobile/src/features/browser/BrowserPreviewRouteScreen.tsx`: missing Android Material 3
     app bar / bottom safe-area / platform modifier label (`Control` vs `Command`) / backdrop
     dismiss / keyboard avoidance.
  10. `apps/mobile/modules/goat-native-controls/android/` &
      `apps/mobile/modules/goat-terminal/android/`: navigation bar contrast enforcement remained
      enabled on API 29+, Inbox `Badge` used `colorScheme.error` instead of the GOAT 2 blue
      Needs-you/Unread accent, Android hardware keyboard commands lacked full shortcut coverage, and
      terminal hardware key encoding / selection handle tinting trailed iOS.

## Decisions

- **Ownership boundary (2026-12-08)**: Kept all edits strictly inside Lane A4 owned directories
  (zero edits to `Stack.tsx`, `App.tsx`, `features/workspace/`, `features/layout/`, `features/threads/`,
  `features/keyboard/`, shared glass/symbol components, or `*.ios.*` files).
- **Android legal header without touching `Stack.tsx` (2026-12-08)**: `AppBar.android.tsx:83-95`
  already emits `<NativeStackScreenOptions options={{ headerShown: false, title }} />` inside
  `useLayoutEffect`, matching every other Settings child route (`SETTINGS_PAGE_OPTIONS` in
  `Stack.tsx`). Route-level `headerShown: false` on `SettingsLegal` remains an optional A1
  first-frame polish follow-up since `Stack.tsx` is outside A4 ownership.
- **Round 1 review P1 — Terminal hardware keyboard precedence (2026-12-08)**:
  - Reported by independent Codex `gpt-6.1-terra` xhigh reviewer on commit `a7a9dccb5be`:
    `GoatKeyboardCommandsView.dispatchKeyEvent` intercepted `Ctrl+K`, `Ctrl+N`, `Ctrl+[` before
    calling `super.dispatchKeyEvent`, stealing shell shortcuts whenever `GoatTerminalView` had
    focus.
  - Decision: Extracted `GoatKeyboardCommandsDispatcher` in
    `apps/mobile/modules/goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/GoatKeyboardCommandsModule.kt`.
    When `isFocusedInTerminal(root)` detects focus inside `expo.modules.goatterminal.GoatTerminalView`
    (by exact class name or `goat-terminal-*` content description), `dispatch` immediately delegates
    to `superDispatch(event)` without running app shortcuts. Added Robolectric unit tests in
    `:goat-native-controls` and a cross-module Robolectric integration test in
    `:goat-mobile-terminal-native` verifying `Ctrl+K`, `Ctrl+N`, `Ctrl+[`, `Ctrl+\`, `Ctrl+C`,
    `Escape`, and `DPAD_UP`/`DPAD_DOWN` reach the terminal encoder with zero app commands fired.
- **Round 1 review P2 — Android sheet height distribution (2026-12-08)**:
  - Reported by independent reviewer on commit `a7a9dccb5be`: using `flex-1` on both the backdrop
    `Pressable` and the sheet `View` in `FleetSwitcherSheet.tsx` and `ThreadListFilters.tsx` split
    height ~50/50 instead of giving the sheet 88%/85%.
  - Decision: Changed backdrop `Pressable` to `absolute inset-0` inside a `relative flex-1 justify-end`
    `KeyboardAvoidingView`, and set Android sheet height explicitly to `h-[88%] max-h-[88%]`
    (`FleetSwitcherSheet.tsx`) and `h-[85%] max-h-[85%]` (`ThreadListFilters.tsx`), keeping `flex-1`
    on iOS `formSheet`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_android_a4_screens_controls` | Lane A4 | Android screens & native controls parity (initial slice) | `a7a9dccb5be` (2026-12-08) |
| `goat2_android_a4_screens_controls` | Lane A4 | Merge `origin/goat2` (`794b59cb699`) resolving `#4573` filter test | `f6a1320a564` (2026-12-08) |
| `goat2_android_a4_screens_controls` | Lane A4 | Round 1 review P1/P2 fixes + Robolectric integration tests + devlog | updated on commit |

## Verification Proofs

- Observed on `f6a1320a564` + working-tree P1/P2 fixes (2026-12-08):
  - `pnpm --filter @goat/mobile typecheck` -> exit 0 (0 TS errors).
  - Serialized Gradle (`--no-daemon --max-workers=4`, JDK 21):
    `./gradlew :goat-native-controls:testDebugUnitTest :goat-native-controls:compileDebugKotlin :goat-mobile-terminal-native:testDebugUnitTest`
    -> `BUILD SUCCESSFUL in 34s` (Robolectric unit + focused-terminal integration tests passed).
- Re-run on final exact head before push: full A4 Vitest suite, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`, Android 15 emulator Light/Dark UI pass,
  iOS Simulator exact-head boot proof, and Round 2 independent review (`continueFrom`, `gpt-6.1-terra` xhigh).
- `NOT RUN:` full Android APK `assembleDebug` (reused pre-installed dev-client APK per single-builder
  directive; Kotlin syntax and behavior verified via `:goat-native-controls:compileDebugKotlin`,
  `:goat-native-controls:testDebugUnitTest`, and `:goat-mobile-terminal-native:testDebugUnitTest`),
  full monorepo Rust workspace tests (no Rust files modified).

## Open Gaps

- P2 (outside A4 ownership): `apps/mobile/src/Stack.tsx` sets `LEGAL_DOCUMENT_HEADER_OPTIONS`
  (`headerShown: true`) on `SettingsLegal`; `AppBar.android.tsx` hides it in `useLayoutEffect`, but
  Lane A1 can set `headerShown: Platform.OS !== "android"` at route level to avoid a first-frame
  native header flash.
