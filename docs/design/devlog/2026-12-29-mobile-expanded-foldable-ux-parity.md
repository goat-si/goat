# 2026-12-29 — Mobile Expanded & Foldable Screen UX Overhaul (Android + iOS 1:1 Parity)

## Context & Reported Symptoms

From unfolded Galaxy Fold (Korean locale):
1. **IME auto-fullscreen flip-flop:** Opening the composer keyboard on unfolded Galaxy Fold (`600–839dp`) abruptly collapsed the sidebar and rail into fullscreen (`composerKeyboardActive` in `AdaptiveWorkspacePanes.kt`), and blurring/tapping outside abruptly popped the sidebar and rail back open.
2. **Undiscoverable fullscreen / sidebar toggle & duplicate leading chrome:** `toggleSidebar()` on Android was only wired to hardware keyboard `Ctrl+\`, with zero touch button on screen, while detail root headers (`ThreadHeaderBar`, `GoatBotChatHeader`, `NewTaskScreenHeader`, `PullRequestCardHeader`) still showed a `←` Back arrow beside the already-visible sidebar and rail `≡`.
3. **Crushed foldable sidebar & misaligned 760dp/pt chat columns:** Unfolded Galaxy Fold clamped sidebar width to `204–212dp` (30%), clipping `전체 기기 · 24/25` to `전체 기기 · 24/`, truncating titles to `GO...`, erasing project metadata, overlapping 3-column `PinnedBotsStrip`, and crushing the Bots tab header pill. On wide tablets/iPad fullscreen, composers stretched full-width while thread feeds centered at `760dp/pt`.

## Root Causes & Fixes (Android + iOS 1:1 Parity)

### 1. User-Authoritative Sidebar / Fullscreen State (Zero IME Flip-Flop)
- **Android (`AdaptiveWorkspacePanes.kt`, `AdaptiveWorkspaceLayout.kt`, `FoldBandAndComposer.kt`, `GoatBotChatTranscript.kt`):**
  - Removed the `composerKeyboardActive` auto-collapse rule so keyboard open/close, composer focus/blur, tapping outside, and sending never flip sidebar/fullscreen state.
  - Persisted `AdaptiveWorkspaceController.sidebarPreferredVisible` via `rememberSaveable(saver = AdaptiveWorkspaceController.Saver)` across rotation, locale changes, and activity recreation.
  - Replaced `SideEffect`-lagged boolean reads with synchronous `LocalAdaptiveDetailState` + entry-key-scoped `detailRootEntryKey` (`LocalGoatEntryKey.current`), eliminating 1-frame icon flash and preventing `OverlayLayer` cards from losing Back.
  - Replaced shared `composerEditing` boolean with per-field focus tokens so outgoing animated route disposal cannot clobber incoming focus; removed redundant `.dismissKeyboardOnTouch()` on `GoatBotChatTranscript`.
- **iOS (`WorkspacePadShell.swift`, `ThreadWindowMetrics.swift`, `ThreadDetailView.swift`, `ThreadReviewScreen.swift`):**
  - Added `WorkspacePadSidebarTogglePolicy` to hide Maximize on empty detail root (`isListRoot && sidebarVisible`, matching Android `isListPinned`), keep `Show sidebar` if collapsed, and compute toggle target from effective `isSidebarShown` so transient `lateAnswer` cannot invert tap intent.
  - Guarded `splitVisibility.set` with `!holdsFilesColumn` and extended `WorkspaceSidebarAnswers.expect()` to `2.5s` (exceeding `untilFilesColumnIsGone`'s `2s` wait) so UIKit narrow-collapse callbacks cannot overwrite user `columnVisibility`.
  - Scoped `ThreadDetailBackPolicy.hidesBackButton(usesColumns:hasModalPresentation:pathCount:)` strictly to unobstructed iPad split root so nested threads/side-chats, iPhone Plus/Pro Max landscape, and presented modal stacks always keep Back.
  - Restored single `Back to chat` control on `ThreadReviewScreen` and gated its inline Changed files pane via `ThreadReviewAuxiliaryPolicy` (`viewportWidth >= 820pt`).

### 2. Discoverable Fullscreen / Show Sidebar Toggle (9 Locales, Natural Korean)
- Shared leading control grammar at split detail root: **`OpenInFull` / `arrow.up.left.and.arrow.down.right`** (`Maximize content` / `전체 화면`) when sidebar is visible, switching to **`ViewSidebar` / `sidebar.left`** (`Show sidebar` / `사이드바 보기`) when in fullscreen.
- Wired on Android across `ThreadHeaderBar`, `GoatBotChatHeader`, `NewTaskDraftScreen`, and `PullRequestDetailScreen` via `AdaptiveDetailLeadingButton` + `rememberAdaptiveDetailLeadingKind`.
- Unified iOS `WorkspacePadShell` and `IPadAdaptiveWorkspaceView` via `WorkspaceSidebarTogglePresentation`, updated `Localizable.xcstrings` (`"source:Maximize content"` Korean → `"전체 화면"`, added `"source:Show sidebar"` across all 9 locales), and added matching strings across all 9 Android `values*/strings.xml` files.

### 3. Readable Expanded Sidebar Widths, Zero Clipping, and 760dp/pt Centered Columns
- **Android (`AdaptiveWorkspaceMetrics.kt`, `ThreadsFilterRow.kt`, `MachinePill.kt`, `ThreadsComponents.kt`, `ThreadsRowMetaComponents.kt`, `BotsTabHeader.kt`, `PinnedBotsStrip.kt`, `AdaptiveSplitHost.kt`):**
  - Raised foldable sidebar geometry (`600–839dp`) from `204–212dp` (30%) to `228–296dp` (40%, keeping detail `>= 320dp`; Galaxy Fold `673dp` → `269dp` sidebar + `352dp` detail; `700dp` → `280dp` matching iPad).
  - Made `ThreadsFilterRow` + `MachinePill` width-aware so `전체 기기 · 24/25 ▾` renders whole without mid-count clipping.
  - Tightened narrow-sidebar row padding (`12dp`) and capped `machineLabel` (`84dp`) with minimum project-segment width (`64dp`) so project names are never erased.
  - Folded Bots header `Search` + `Connect apps` into a `More` menu below `315dp` (except while search is open) and stepped `PinnedBotsStrip` down to 2-per-row below `288dp` inner width.
  - Omitted duplicate `"Bots"`/`"Threads"` heading in `SplitHomeDetail` when the sidebar is visible.
  - Applied `Modifier.goatChatColumn()` (`760dp` centered) across `ThreadComposerComponents`, `ThreadBarsColumn`, `ThreadComposerSection`, `GoatBotChatTranscript`, `GoatBotChatScreen`, `GoatBotComposerBar`, `NewTaskDraftScreen`, and `NewTaskDraftComposer`.
- **iOS (`WorkspaceTabHeader.swift`, `BotsTabView.swift`, `PinnedBotsStrip.swift`, `ThreadRowView.swift`, `ThreadDetailView.swift`, `GoatBotChatView.swift`, `NewTaskDraftScreen.swift`):**
  - Added `WorkspaceTabHeaderLayout.foldsExtraActions` (`containerWidth < 320pt`, unfolded while searching, preserving `accessibilityValue` reauth dot) and capped `WorkspaceMachinePill` widths (`168pt` compact / `210pt` full).
  - Stepped `PinnedBotsLayout` down to 2-per-row below `288pt` inner width (`resolvedPerRow`), capped `ThreadRowView` `meta.environment` at `108pt` with `56pt` origin floor, and centered `ThreadDetailView`, `GoatBotChatView`, and `NewTaskDraftScreen` chat columns to `760pt`.

## Reviews & Verification

- **Independent `$cxc-dev-design` Visual & UX Parity Gate:** Round 1 FAIL (4 P1s fixed) → Round 2 **PASS** (0 P0/P1 across 20 Light/Dark renders + diff).
- **Independent Code C-Gate Review:** Round 1 FAIL (3 P1s + 4 P2s fixed) → Round 2 **PASS** (0 P0/P1/P2).
- **Failing-first red → green regressions:**
  - Android: `ExpandedScreenUxParityTest` (3/4 failed pre-fix → all pass post-fix), `AdaptiveWorkspacePanesTest`, `AdaptiveWorkspaceMetricsTest`, plus 6 Robolectric suites (`ExpandedScreenRobolectricTest`, `AdaptiveWorkspaceRobolectricTest`, `AdaptiveFoldBandRobolectricTest`, `AdaptiveBackChordRobolectricTest`, `FoldSplitBotChatRobolectricTest`, `SplitThreadPullRequestsTest`).
  - iOS: `ExpandedScreenUxParityTests` (red pre-fix → 7/7 pass), `Wave12DAdaptiveLayoutTests` (10/10), `Wave12DAdaptiveStateTests` (4/4), `Build32VoiceOverTests` (all pass), `Build26ShellA11yIpadTests` (all pass).
- **Ratchets & discipline:** `node scripts/check-native-mobile-ratchets.ts` (0/0), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `pnpm check:parity` (0 findings), `crates/goat2-host-core/src` (`+0L`).
- `NOT RUN:` Live physical Galaxy Fold hardware / iOS Simulator `xcodebuild` paired E2E (`scripts/mobile-paired-e2e.ts`) — verified via Robolectric Compose + macOS SwiftUI `NSHostingView` headless Light & Dark renders and unit test suites.
