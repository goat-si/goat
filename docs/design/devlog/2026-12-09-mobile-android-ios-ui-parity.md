# Mobile Android ↔ iOS UI & Live Behavior Parity (`apps/mobile`)

- **Branch:** `goat2_mobile_android_ios_ui_parity`
- **Base:** `7fc45fb11ca` (`origin/goat2`, 2026-12-09)
- **Work Class:** C3 (cross-platform mobile shell, floating dock, modals, safe-area & keyboard parity)

## Plan & Pre-Build Audit (P → A)

### Live Side-by-Side + 5-Slice Codebase Audit Findings
1. **Floating Muse Dock & 4-Tab Shell Parity (P0):**
   - Android phones bypassed `WorkspaceMuseDock` and `ThreadsTabHeader`, rendering the legacy flat 5-tab Material 3 bottom bar (`AndroidWorkspaceNavigation` with a 5th `Settings` tab and Sparkles icon instead of the GOAT 2 Bot Face `GoatTabGlyph`), a gray `bg-header` top bar with `rounded-t-[28px]` sheet wrapper, no `[G]` account avatar on Threads, and a separate black `New thread` FAB.
   - `AppSymbol.tsx` mapped `"square.grid.2x2"` to `IconApps` (3 squares + `+`) instead of `IconLayoutGrid` (4 squares matching iOS).
2. **Header Logo Clipping (`GOA`) & Native Header Flash (P1):**
   - `WorkspaceConnectionTitle.tsx` allowed a long `Reconnecting to <Machine>` status pill to overlap and clip `GOAT` into `GOA`.
   - `Stack.tsx` omitted `headerShown: Platform.OS !== "android"` on `Home` and `LEGAL_DOCUMENT_HEADER_OPTIONS`, causing a first-frame native header flash on Android phone and a persistent native bar on wide Android layouts.
   - `App.tsx` applied Android `setNavigationBarStyle` only on theme change without retrying when `AppState` becomes `"active"`.
3. **Thread List, Priority Rows, Timers & Live Chat Duplicate Key (P1):**
   - `ThreadDetailScreen.tsx:1372` gave `MobileAutomationStrip` the same sibling React key (`${environmentId}:${threadId}`) as `RenderErrorBoundary` (`bodyMountKey`), triggering a live LogBox error on Thread Chat open.
   - `thread-list-v2-row-appearance.android.ts` disabled dividers and wrapped screen-pane rows in an invisible `20px` radius + `overflow: "hidden"` + `marginHorizontal: 8` container on matching `bg-screen`, misaligning pending rows and clipping live duration timers; `thread-list-pane-clock.tsx` and `AppText.tsx` omitted Android `includeFontPadding: false`.
   - `ThreadFeed.tsx` set Android `scrollIndicatorInsets.bottom` to `0` instead of `bottomContentInset`.
4. **Keyboard Avoidance, Safe Area & Edge-to-Edge Modals (P1/P2):**
   - `ReviewCommentComposerSheet.tsx` reserved a fixed `72dp` bottom padding on Android instead of `8 + 48 + Math.max(insets.bottom, 10)`.
   - `ThreadTerminalRouteScreen.tsx` doubled iOS top padding under its opaque header, missed `insets.bottom` on iOS bottom controls, and left the iOS attach row open while the keyboard was visible.
   - `FileTreeBrowser.tsx` missed bottom safe-area (`insets.bottom + 8`) on Android and bottom search toolbar clearance (`56 + 8`) on iOS.
   - `worktree-setup-sheet.android.tsx` hardcoded `64dp` header height and did not give the sheet body `flex: 1`, clipping bottom actions at the 85% cap.
   - `MobileBotWork.tsx` lacked `MobileSheetSafeArea` keyboard avoidance; `ConnectionsNewRouteScreen.tsx` lacked Android `KeyboardAvoidingView`; `MemoryV2Screen.tsx`, `SettingsMemoryRouteScreen.tsx`, `NotesRouteScreen.tsx`, and `NoteStartWorkRouteScreen.tsx` missed bottom nav-bar / floating dock safe-area clearance.
   - `ThreadListFilters.tsx`, `FleetSwitcherSheet.tsx`, `FilePreview.tsx`, `MobileBotWork.tsx`, `MobileBotTemplateSheet.tsx`, `MobileBotPackageSheet.tsx`, `MobileBotProfileSheet.tsx`, and `MobileBotFileViewer.tsx` omitted `statusBarTranslucent` and/or `navigationBarTranslucent` on `<Modal>`.
   - `Dialog.android.tsx` lacked `decorFitsSystemWindows: false` + `imePadding()` on prompt dialogs, duplicated `request.title` as the text field label, used `--color-prominent-action` instead of `--color-primary` for Material You confirm buttons, and defaulted `dismissable` to `true`.
   - `Sheet.android.tsx` lacked `preferredCornerRadius={28}`; `MediaActionsMenu.tsx` omitted `themeVariant`; Android touch targets under `48dp` across shell/media/filter controls lacked `Platform.OS === "android"` sizing or `hitSlop`; `SegmentedControl.tsx` dark/light selection tokens trailed `SegmentedControl.ios.tsx`.

### Phase A Pre-Build Audit (`codex` / `xai/grok-4.7`, 2 rounds)
- Caught and resolved before coding:
  - Forward `settingsOpen` from `AndroidWorkspaceTabsProvider` into `WorkspaceTabsProvider` and mount `WorkspaceMuseDock` (tabs-only) in `AdaptiveWorkspaceLayout`'s `compactAndroidSettings` slot (keeping `AndroidWorkspaceNavigation` for tablet `rail`) so Android Settings never traps users and keeps full iOS parity.
  - Remove `{ ...insets, bottom: 0 }` override on phone root & phone Settings so the overlay `WorkspaceMuseDock` receives real `insets.bottom`, and feed `museDockBottomClearance` across all Android phone Settings pages via `SettingsScreen` + `ScreenScrollView`.
  - Strictly gate phone Threads chrome & workspace search by `tabHeaderAbove` so Android split-view / tablet keeps `primarySidebarSearchQuery`, `HomeHeader`, and `AndroidHomeFabLayout`.
  - Keep `Dialog.android.tsx`'s contrasted destructive fill pair and gate shared 48dp touch-target bumps with `Platform.OS === "android"` or `hitSlop` so iOS stays 44pt.

### Scope Guard
Zero edits to the 6 sibling-owned files (`apps/mobile/index.ts`, `apps/mobile/src/persistence/simulator-keychain-fallback.ts`, `apps/mobile/src/hooks/useSideChatCommand.ts`, `apps/mobile/src/components/ThreadComposer.tsx`, `apps/mobile/src/hooks/useSideChatHeader.ts`, `packages/v1/client-runtime/src/goat2/commandMethod.ts`).

## Verification Proofs
- Red-first parity suite `apps/mobile/src/features/workspace/android-ios-parity.test.ts`: failed RED (16 failed / 1 passed) before implementation; passes GREEN (17/17) after implementation.
- `pnpm --filter @goat/mobile typecheck` -> exit 0.
- Affected mobile Vitest suites (56 files, 539 tests including `AppSymbol.test.tsx`, `Dialog.android.test.tsx`, `WorkspaceRootScreen.android.test.tsx`, `androidEdgeToEdge.test.ts`, `MemoryV2Screen.test.tsx`, `SettingsMemoryRouteScreen*.test.tsx`, `ConnectionsNewRouteScreen.test.tsx`, `NoteStartWorkRouteScreen.test.tsx`, `ThreadDetailScreen.*.test.tsx`) -> 56/56 files, 539/539 tests passed.
- `pnpm check:ratchets` -> exit 0 (all ratchets pass).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified on final commit head.
- Live E2E verification on both iOS Simulator (`iPhone 17e`, iOS 27.0) and Android Emulator (`goat-dev`, API 35) via GOAT `device.open` + `screen.phone()`:
  - Verified Light & Dark Mode parity across Threads, Bots, Account Menu, Settings (tabs-only floating Muse Dock + returning to Threads via dock), and Thread Chat (confirmed 0 LogBox duplicate-key errors and 0 Metro JS errors).
- `NOT RUN:` Full Rust workspace `cargo test --workspace` (no Rust files modified); full 836-file mobile suite post-edit (ran targeted 56-file suite covering all modified modules + ratchets; baseline full run had 2 preexisting unrelated failures in `src/i18n/catalogs.test.ts` and `src/reactCompilerCoverage.test.ts` on `MobileBotChatSwitcher.tsx`/`GoatBotScreen.tsx`); Android Gradle APK rebuild & iOS TestFlight archive (pure TS/JS changes verified live via Metro dev client on both platforms).
