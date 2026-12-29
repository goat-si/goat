# Mobile Secondary-Surface UX Parity: Remote Browser, Side Chat, Terminal & Device Preview

- **Date:** 2026-12-29
- **Class:** C3+ (iOS + Android 1:1 UX parity + pure-logic core helpers)
- **Base SHA (`origin/goat2`):** `51d05d16507`
- **Scope:** `apps/mobile-ios/`, `apps/mobile-android/`, `crates/goat2-client-core/src/domains/side_chats.rs` (`crates/goat2-host-core/src` `+0L` untouched; UniFFI ABI untouched to keep prebuilt native bindings green).

## Phase P: Research Synthesis & 4-Layer Wiring Table

### Verified Ground Truth (Two Parallel Read-Only Research Lanes)
1. **Browser tab ownership & metadata:**
   - Tabs opened from mobile (`live_view_navigate` with `openNewTab: true`) always receive `owner: "agent"` on both headless (`crates/goat2-host-screen/src/screen/relay/tab_list.rs`) and desktop relay (`apps/desktop/src/preview/automation/AutomationPorts.ts`).
   - Current Rust hosts intentionally emit `title: None, url: None` on `browser_tab_owner` frames (`tab_relay.rs:427-458`, `thread_feed.rs:420-440`). Therefore View Mode URL display must track locally navigated/opened URLs (plus `tab.url` if provided) and omit the URL pill cleanly when unknown (`PHIL-02`, zero fake empty boxes).
   - Previously iOS silently vanished "Close tab" on `owner != .agent` (`RemoteBrowserViewModel.swift:196-210`), while Android ignored `owner` (`RemoteBrowserUiState.kt:95-99`). Both now align: agent tabs (and unlisted tabs when `!ownersReady` on headless/no-list hosts) are closable with confirmation; personal PC tabs (`owner == .person`) keep the control visible in place, dimmed, with an explicit explainer ("내 컴퓨터 탭은 PC에서 닫기" / "PC browser tab — close on computer").
2. **Side Chat RPCs & archived visibility:**
   - Real host RPCs: `create_side_chat`, `archive_thread(archived: true/false)`, `delete_thread`. Confirmed ZERO host RPC for "send summary to main thread" — never ship fake stubs.
   - `archive_thread(archived: true)` keeps the archived side chat card in memory in `frames.liveThreads()` (iOS) and `workspaceFlow.value.threads` + `threadsListMetadata` (Android), with `isArchived = true` and `sideChatOf = parentID`. Pure Rust helper `archived_side_chats` (mirrored 1:1 in Swift/Kotlin) surfaces them for the collapsible "Archived side chats" disclosure with Reopen (`setThreadArchived(false)`) and Delete (`deleteThread`).
3. **Draft preservation:** Both iOS (`ComposerDraftStore.live`) and Android (`ThreadDraftStore.forProcess()`) persist drafts synchronously on edit and flush on disappear/dismiss; we add explicit regression tests proving unsent side-chat drafts survive keyboard dismissal and collapse/back navigation.
4. **Options compared (UX & Design System):**
   - *Close grammar:* Chose **Option A** (presentation-matched safe exit `chevron.down` on modal overlays & Side Chat collapse, native `<` on pushed Terminal; explicit semantic end actions `탭 닫기` / `✓ 끝내기` / `종료` — banning bare `xmark` for destroy) over Option B (universal `v` + bare red `xmark`).
   - *Remote Browser:* Chose **Option A** (mode-split View vs Direct Control dock, opaque Tabs Management Sheet with per-tab close + PC-tab note + Close All Agent Tabs, dark canvas stage `#101114` with 1-finger remote vs 2-finger local zoom arbitration in Direct Control and pinch/double-tap zoom in View mode, reversible hidden float via `ThreadStatusLine` / `ThreadActivityPill` + `Show preview` / `Close tab`) over Option B (persistent dimmed bar + zoom toggle).
   - *Side Chat:* Chose **Option A** (direct `✓ 끝내기` header control with dynamic-width compact budget + `⋯` Delete/actions + swipe-to-archive / context menu / collapsed Archived Side Chats disclosure in sheet) over Option B (everything buried inside `⋯`).

### 4-Layer Wiring Table (15 Lines)
| # | Capability / Surface | Layer 1: Pure Logic | Layer 2: Host / Client RPC | Layer 3: iOS UI (`apps/mobile-ios`) | Layer 4: Android UI (`apps/mobile-android`) |
|---|---|---|---|---|---|
| 1 | Unified Close Grammar (Browser) | `RemoteBrowserTabClosability` | `live_view_close_tab` (existing) | `RemoteBrowserScreenView` (`chevron.down` dismiss + explicit close/tabs) | `RemoteBrowserScreen` (`KeyboardArrowDown` + explicit close/tabs) |
| 2 | Unified Close Grammar (Device Preview) | Existing `DevicePreviewViewModel` | None (watch-only) | `DevicePreviewScreenView` (`chevron.down` dismiss; `ellipsis` expand) | `DevicePreviewScreen` (`KeyboardArrowDown` dismiss; `MoreHoriz` expand) |
| 3 | Unified Close Grammar (Terminal) | Existing `TerminalViewModel` | `terminal_close` (existing) | `TerminalView` (`chevron.left` back; `power` close shell + confirm) | `TerminalComponents` (`ArrowBack` back; `PowerSettingsNew` close + confirm) |
| 4 | Browser Tabs Sheet & Close All Agent Tabs | `closeAllAgentTabs()` + `RemoteBrowserTabClosability` | Sequential `live_view_close_tab` | `RemoteBrowserTabsSheet` (per-tab close/swipe, PC-tab note, Close all) | `RemoteBrowserTabsSheet` (per-tab close/swipe, PC-tab note, Close all) |
| 5 | Personal PC Tab Explainer (No Silent Vanish) | `tabCloseBlockedReason` (`owner == .person`) | No remote close sent | Dimmed close button + inline/tap PC-tab note (`PHIL-04`) | Disabled close button + inline/tap PC-tab note (`PHIL-04`) |
| 6 | Browser View Mode vs Direct Control Dock | `knownURLByTabId`, `showsInteractiveAddressBar` | `takeControl`/`releaseControl`/`navigate` | `RemoteBrowserControlDock` (URL host pill + Copy/Open + `직접 제어` / expanded control dock) | `RemoteBrowserControlDock` (URL host pill + Copy/Open + `직접 제어` / expanded control dock) |
| 7 | Browser Dark Canvas & Conflict-Free Zoom | `RemoteBrowserViewportZoom` (inverse point transform) | `sendInput` (inverse-mapped coords) | `RemoteBrowserViewportView` (dark stage, 1f/2f split, `100%` reset chip) | `RemoteBrowserPictureCard` (dark stage, 1f/2f split, `100%` reset chip) |
| 8 | Reversible Hidden Browser Float | `RemoteBrowserFloatDismissals.unhideAll` / `BrowserFloatHiddenCards.unhideAll` | `live_view_close_tab` (existing) | `RemoteBrowserThreadFloat` (`chevron.down` hide) + `ThreadStatusLine`/`Sheet` (`브라우저 열림 (N)` + Show preview + Close tab) | `Wave11FBrowserCard` (`KeyboardArrowDown` hide) + `ThreadActivityPill`/`WorkSheet` (`브라우저 열림 (N)` + Show preview + Close tab) |
| 9 | Side Chats Sheet: Archive + Delete + Archived | `crates/goat2-client-core/.../side_chats.rs::archived_side_chats` | `archive_thread(true/false)`, `delete_thread` | `ThreadSideChatsSheet` (swipe-to-archive, `⋯` Archive/Delete, collapsed Archived disclosure + Reopen) | `ThreadSideChatsSheet` (swipe-to-archive, `⋯` Archive/Delete, collapsed Archived disclosure + Reopen) |
| 10 | Side Chat Header (`v` + `✓ 끝내기` + `⋯`) | `ThreadHeaderCompactBudget` / `splitThreadHeaderPillActions` | `archive_thread(true)`, `delete_thread` | `ThreadDetailView` + `ThreadHeaderToolbar` (`chevron.down`, parent subtitle, `✓ 끝내기`, `⋯` Delete) | `ThreadRouteHeader` + `ThreadHeaderBar` (`KeyboardArrowDown`, parent subtitle, `✓ 끝내기`, `⋯` Delete) |
| 11 | Side Chat Draft Preservation | `ComposerDraftStore` / `ThreadDraftStore` | Local persistence (existing) | Verified + unit test on keyboard dismiss & back/collapse | Verified + unit test on keyboard dismiss & back/collapse |
| 12 | Bilingual Copy (KO + EN, `>= 12pt/sp`) | `RemoteBrowserL10n`, `ThreadSideChatCopy` | N/A | `Localizable.xcstrings` + `RemoteBrowserL10n.swift` | `values/strings_*.xml` + `values-ko/strings_*.xml` |
| 13 | Snapshot & Unit Proof (iOS) | `swift test` targeted suites | Mock/preview services | `Wave11ARemoteBrowserTests`, `Build18ThreadActionsSideChatTests`, `SideChatResumeTests`, Light+Dark PNG snapshots | — |
| 14 | Unit & Robolectric Proof (Android) | `./gradlew testDebugUnitTest` targeted suites | Mock/preview clients | — | `Beta21BrowserBoardConnDiagTest`, `Beta26LiveViewTest`, `ThreadSideChatsScreenTest`, `ThreadHeaderModelTest`, Light+Dark Compose captures |
| 15 | Discipline & Parity Gates | `cargo test -p goat2-client-core` | `crates/goat2-host-core/src` `+0L` | `node scripts/check-discipline.ts origin/goat2` + `pnpm check:parity` | Same gates |

## Phase A: Pre-Build Audit & Resolutions (Round 1)

Independent read-only `$cxc-dev-design` + Contract Gate audited the Phase P plan (`REVISE` with 3 P0 + 8 P1 items). All 11 items are folded into Phase B execution below:

### P0 Resolutions
1. **P0-1 (`deleteThread` contract & gating):**
   - Expose `deleteThread(threadID:)` on iOS `GoatCoreClientProtocol` (fail-closed default + `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, `DeferredLiveGoatCoreClient`, `PreviewGoatCoreClient`) and verify Android `ThreadsListActionsClient` / `CutoverGatedGoatCoreClientDelegates` forwarding on thread detail.
   - Gate `✓ 끝내기`, swipe-to-archive, Reopen (`setThreadArchived(false)`), and Delete (`deleteThread`) on `canOperate && !isRemoteMachine`.
   - Every `delete_thread` call sits behind a destructive confirmation dialog and navigates back to parent if deleting the currently open side chat.
2. **P0-2 (`RemoteBrowserTabClosability` truth table + hard test invariants):**
   - Truth table across iOS & Android:
     - `tabId == nil/blank` or missing control capability/access or `disconnected`/`windowGone` -> `.unavailable`
     - `tab` in `tabs`: `.agent` -> `.closable`; `.person` -> `.blockedPersonalPcTab`; `.unknown/.other` -> `.unavailable`
     - `tab` absent from `tabs`: `!ownersReady` (Android no-list host) -> `.closable`; `ownersReady` (`tabsLoaded` on iOS) -> `.unavailable` (except locally tracked `openedTabId` inserted as `.agent`).
   - Preserve `RemoteBrowserViewModel.isAgentTab(_:in:)`, `.confirmationDialog(`, and `confirmsCloseTab = true` in `RemoteBrowserScreenView.swift`; keep all `closeTab` calls strictly out of `RemoteBrowserThreadFloat.swift` and `LiveBrowserFloatOverlay.swift`.
3. **P0-3 (Source-scan invariants):**
   - Preserve `Build19DevicePreviewTests` invariants (`barSafeAreaTopPadding`, no `.ignoresSafeArea(edges: .top)` in `DevicePreviewScreenView`/`RemoteBrowserScreenView`, no `.ignoresSafeArea(` in `LiveBrowserFloatOverlay`, no `.padding(.top, 12)` in `DevicePreviewScreenView`, exact `device-preview-controls-bar`/`backdrop` sort-priority lines).
   - Preserve `Build22SettingsUsageAccountTests` invariants (`viewModel.emergencyStop()` in `RemoteBrowserControlDock.swift`, zero `resumeComputerUse()`/`resumeButtonTitle`/`viewModel.stopDisclosure` in dock/screen).
   - Preserve `S8TerminalAttachOutputTests` invariants in `TerminalView.swift`.

### P1 Resolutions
4. **P1-1 (Variable-width Side Chat header budget):** Extend `ThreadHeaderCompactBudget` (iOS) and `splitThreadHeaderPillActions` (Android) for the Side Chat `✓ 끝내기` / `✓ Done` chip, folding to icon-only `✓` (44pt/48dp target, full a11y label) when width or `fontScale >= 1.25` / AX Dynamic Type would squeeze title below `minTitleWidth` (`116pt` iOS / `92dp × scale` Android). Add Side Chat leading `chevron.down` back button on iOS (`.navigationBarBackButtonHidden(isSideChat || headerLayout.usesSplitView)`) & Android (`KeyboardArrowDown`), covered by `ThreadHeaderRenderedBarTests` at 320/375/390/430pt.
5. **P1-2 (Archived Side Chats reachability at 0/1 active):** Carry `archivedThreads` in `ThreadSideChats`; keep status line silent when `active.isEmpty` (`PHIL-02`), open `ThreadSideChatsSheet` when `active.count > 1 || !archived.isEmpty` (and expose `사이드 채팅` sheet entry from thread actions menu even at 0 active when archived exist).
6. **P1-3 (Reactive hidden float + iOS status sheet parity):** Make `RemoteBrowserFloatDismissals` `@Observable` observed by `LiveBrowserFloatOverlay`; wire `browserTabs`, `hasHiddenBrowserFloat`, `onShowBrowserPreview` (`unhideAll`), and `onCloseBrowserTab` (with confirmation) into iOS `ThreadStatusSheet` and add `hasHiddenBrowserFloat` + `onShowBrowserPreview` into Android `ThreadLiveActivitySections`.
7. **P1-4 (Single multi-touch gesture architecture):**
   - Android: single `awaitPointerEventScope` multi-touch state machine (`>= 2` pointers lock local pinch/pan zoom; `1` pointer pans locally in View Mode when zoomed > 1x + double-tap 1x<->2.2x; in Direct Control, `1` pointer forwards inverse-zoom-mapped tap/scroll with 0ms click delay and zero leaked `mouseDown`/scroll during 2-finger zoom).
   - iOS: unified multi-touch gesture host (or UIKit `UIPinchGestureRecognizer` + 2-finger `UIPanGestureRecognizer` + deferred 1-finger remote gesture) so 2-finger zoom NEVER leaks a `mouseDown`.
   - `100%` zoom reset chip (`>= 44×44pt`/`48×48dp`, `--radius-control`, opaque) shown ONLY while `zoomScale > 1.01` (`PHIL-02`).
8. **P1-5 (Privacy Rule 6 + stale-URL invalidation):** Keep `RemoteBrowserTabsSheet` rows positional (`브라우저 1` / `Browser 1`) + owner cue (`에이전트` / `내 컴퓨터`) when host omits title/URL. In View Mode dock, prefer host `tab.url`; invalidate locally tracked `knownURLByTabId[tabId]` on `goBack()`, `goForward()`, `sendInput` click, or `agentStepRunning` transitions; omit URL pill cleanly when unknown (`PHIL-02`).
9. **P1-6 (`DESIGN.md` token & typography compliance):** `--radius-control` (`10pt/10dp`) monochrome buttons/inputs (no new capsule soup, no nested pill borders), semantic tokens only (no raw hex/RGB literals; use `palette.codeBackground` / `colors.terminalCanvas` for dark browser stage), 100% opaque sheets (`INV-06`), `>= 12pt/sp` everywhere (`INV-07`, replace `.caption2` in float badge), `600` (`semibold`) Korean emphasis, zero extra opacity stacked on Dark faint text.
10. **P1-7 (1:1 iOS/Android symmetries):** Uniform Tabs trigger visibility on `surface == .browser`; unified Direct Control dock vertical order (`Status -> AddressBar -> ControlRow -> TextEntry -> KeyRow`); Device Preview `chevron.down` + `ellipsis`/`MoreHoriz` on expanded, collapsed, and embedded bars; Terminal keeps `chevron.left`/`KeyboardArrowLeft` and swaps close-shell icon to `power`/`PowerSettingsNew`; iOS `ThreadSideChatsSheet` uses `.listStyle(.plain)` `List` for native swipe-to-archive; Android uses end-to-start `SwipeToDismissBox` + explicit `48dp` `⋯` row menu.
11. **P1-8 (Modular file extraction — zero growth on 600L+ files):**
    - **Rust:** `crates/goat2-client-core/src/domains/side_chats.rs` (`archived_side_chats` + unit tests).
    - **iOS new files:** `RemoteBrowserTabClosability.swift`, `RemoteBrowserViewportZoom.swift`, `RemoteBrowserTabsSheet.swift`, `RemoteBrowserViewModel+CloseAll.swift`, `RemoteBrowserViewModeDock.swift`, `ThreadSideChatsSheet.swift`, `ThreadSideChatHeaderControls.swift`.
    - **Android new files:** `RemoteBrowserTabClosability.kt`, `RemoteBrowserViewportZoom.kt`, `RemoteBrowserTabsSheet.kt`, `RemoteBrowserControlDock.kt`, `RemoteBrowserPictureStage.kt`, `RemoteBrowserCloseAll.kt`, `ThreadSideChatsSheet.kt`, `ThreadSideChatHeaderActions.kt`.

## Phase B: Implementation Log

### Rust Client Core (`crates/goat2-client-core`)
- Added pure `archived_side_chats(parent_id, machine, cards) -> Vec<String>` and unit test `archived_side_chats_filters_and_sorts_newest_first` in `crates/goat2-client-core/src/domains/side_chats.rs` (`+75L`).
- `crates/goat2-host-core/src`: `+0L` untouched; UniFFI `.udl` / FFI bindings: `+0L` untouched.

### iOS (`apps/mobile-ios`)
- **New modular files:**
  - `Sources/Features/LiveView/RemoteBrowser/RemoteBrowserTabClosability.swift` (unified closability truth table + safe `RemoteBrowserHostURL`)
  - `Sources/Features/LiveView/RemoteBrowser/RemoteBrowserViewportZoom.swift` (pure zoom/pan clamping, double-tap toggle, inverse coordinate mapping)
  - `Sources/Features/LiveView/RemoteBrowser/RemoteBrowserViewModel+CloseAll.swift` (`closeAllAgentTabs`, active closability, safe known-URL tracking)
  - `Sources/Features/LiveView/RemoteBrowser/RemoteBrowserTabsSheet.swift` (opaque sheet, single `✓` active mark, per-tab close + swipe, personal PC tab explainer, `Close all agent tabs`)
  - `Sources/Features/LiveView/RemoteBrowser/RemoteBrowserViewModeDock.swift` (quiet View Mode dock: optional safe host pill + copy/open externally + single action row `Take control` / `Close tab` / Stop)
  - `Sources/Features/Threads/Detail/ThreadSideChatsSheet.swift` (opaque `List(.plain)` with swipe-to-archive, `⋯` menu, destructive delete confirm, collapsed-by-default `Archived side chats (N)` disclosure + Reopen)
  - `Sources/Features/Threads/Detail/ThreadSideChatHeaderControls.swift` (variable-width `ThreadSideChatHeaderBudget`, `ThreadSideChatCollapseButton`, `ThreadSideChatFinishButton`)
  - `Tests/GoatMobileiOSTests/MobileSecondarySurfaceParityTests.swift` (13 unit & guardrail tests + opt-in Light/Dark Korean headless PNG captures)
- **Updated surfaces & wiring:**
  - Unified close grammar across `RemoteBrowserScreenView.swift` (`chevron.down`), `DevicePreviewScreenView.swift` (`chevron.down` + `ellipsis`), `TerminalView.swift` (`power`), `RemoteBrowserThreadFloat.swift` (`chevron.down` hide), and `ThreadStatusSheet.swift` (`chevron.down` dismiss).
  - Dark neutral stage canvas (`palette.terminalCanvas`), UIKit multi-touch host with 1-finger Direct Control `remoteScrollPan` + 2-finger pinch/pan zoom separation (`RemoteBrowserViewportView.swift`), semantic `GoatColorPalette.stopActionFill` (`GoatTokens.swift`), `10pt` rounded-rectangle `RemoteBrowserKeyRow` (`RemoteBrowserKeys.swift`).
  - Reactive `@Observable RemoteBrowserFloatDismissals` (`unhideAll` / `hasHiddenTabs`) wired through `ThreadStatusLine.swift` (`브라우저 열림 (N)` / `Browser open (N)`) and `ThreadStatusSheet.swift` (`Show preview` + gated `Close tab`).
  - Side Chat header `[v] | 사이드 채팅 (parent subtitle) | [ ✓ 끝내기  ⋯ ]` (`ThreadHeaderModel.swift`, `ThreadHeaderToolbar.swift`), `deleteThread` on `GoatCoreClientProtocol.swift` / `CutoverGatedGoatCoreClient.swift`, `canOperate` gating (`ThreadStatusLineView.swift`, `ThreadChromeViewModel.swift`, `LiveGoatCoreClient+ThreadAndInbox.swift`).

### Android (`apps/mobile-android`)
- **New modular files:**
  - `app/src/main/res/values/strings_secondary_ux.xml` & `app/src/main/res/values-ko/strings_secondary_ux.xml`
  - `features/liveview/remotebrowser/RemoteBrowserTabClosability.kt`
  - `features/liveview/remotebrowser/RemoteBrowserViewportZoom.kt`
  - `features/liveview/remotebrowser/RemoteBrowserTabsSheet.kt`
  - `features/liveview/remotebrowser/RemoteBrowserControlDock.kt`
  - `features/liveview/remotebrowser/RemoteBrowserPictureStage.kt`
  - `features/threads/detail/ThreadSideChatsSheet.kt`
  - `features/threads/detail/ThreadSideChatHeaderActions.kt`
  - `app/src/test/java/si/goat/mobile/features/liveview/MobileSecondarySurfaceParityTest.kt` (11 unit & Robolectric Light/Dark Korean PNG capture tests)
- **Updated surfaces & wiring:**
  - 1:1 mirror of all iOS changes: `RemoteBrowserScreen.kt` (shrunk from 733L to ~295L), `RemoteBrowserViewModel.kt`, `RemoteBrowserUiState.kt`, `RemoteBrowserKeys.kt` (`10dp` rounded rectangles), `RemoteBrowserOpenPage.kt` (removed `DockSecondaryCapsuleButton` alias), `Wave11FBrowserCard.kt` (`BrowserFloatHiddenCards.unhideAll` + `KeyboardArrowDown`), `ThreadActivityPill.kt` (`Show preview` + `Close tab`), `DevicePreviewScreen.kt` (`KeyboardArrowDown` + `MoreHoriz`), `TerminalComponents.kt` (`PowerSettingsNew`), `ThreadSideChats.kt` / `LiveSideChats.kt` / `ThreadSideChatsLine.kt`, `ThreadHeaderModel.kt` (labeled `FINISH_SIDE_CHAT` +44dp budget), `ThreadHeaderBar.kt` (`[ ✓ 끝내기  ⋯ ]`), `ThreadRouteHeader.kt`, `ThreadStatusLine.kt`.

---

## Phase C: Verification & Independent Audits

### Automated Test & Parity Proof (Fresh Runs)
- **Rust core:** `cargo test -p goat2-client-core` -> **933 passed, 0 failed** (`side_chats` unit + golden tests passed).
- **iOS (`apps/mobile-ios`):** `swift test --package-path apps/mobile-ios --filter "MobileSecondarySurfaceParityTests|Wave11ARemoteBrowserTests|Build21WorktreesQueueGitBrowserTests|Build18ThreadActionsSideChatTests|SideChatResumeTests|S13aRemoteBrowserFloatTests|IOSP0AuditFixTests|Build19DevicePreviewTests|Build22SettingsUsageAccountTests|S8TerminalAttachOutputTests|ThreadHeaderRenderedBarTests"` -> **148 passed, 0 failed** (including 10 Light + Dark Korean headless captures).
- **Android (`apps/mobile-android`):** `./gradlew :app:testPreviewDebugUnitTest` across `MobileSecondarySurfaceParityTest`, `Beta21BrowserBoardConnDiagTest`, `Beta26LiveViewTest`, `Beta26ThreadStatusLineTest`, `Wave11FRemoteAndInteractiveTest`, `ThreadHeaderModelTest`, `ThreadRouteHeaderTest`, `ThreadSheetsParityTest`, `Beta18DevicePreviewTest`, `Wave11FParity4N5209RemoteTest`, `*SideChat*`, `*RemoteBrowser*`, `*DevicePreview*` -> **BUILD SUCCESSFUL, 0 failed** (including 10 Light + Dark Korean Robolectric native captures).
- **Discipline & Parity:**
  - `node scripts/check-discipline.ts origin/goat2` -> **0 finding(s)**
  - `pnpm check:parity` -> **0 finding(s)** (`surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 66 with shared golden vectors; 0 finding(s)`)
  - `git diff origin/goat2 -- crates/goat2-host-core/src` -> **0 lines (`+0L`)**

### Independent Phase C Audits (2 Rounds)
1. **Independent `$cxc-dev-design` Visual & UX Parity Gate:**
   - Round 1: `REVISE` (1 P0 UIKit 1-finger Direct Control scroll gap, 6 P1 visual/order/duplicate-control/token/copy items, 3 P2 polish items).
   - Round 2 (after fixing all 10 items & regenerating all 20 Light + Dark Korean captures): **`PASS`** (zero P0/P1 remaining).
2. **Independent Code C-Gate Review:**
   - Round 1: `REVISE` (2 P0 iOS scroll & `showsCloseActiveTab`/`closeTab` alignment, 4 P1 permission gating / `+ New side chat` loop / Android labeled Finish width budget / test coverage gaps, 3 P2 items).
   - Round 2 (after fixing all P0, P1, P2-2, P2-3 items & expanding iOS/Android regression tests): **`PASS`** (zero P0/P1 remaining; 2 non-blocking P2 fix-forward notes recorded).

### Unrun Checks (`NOT RUN:`)
- `NOT RUN:` Live iOS Simulator (`GOAT Dev iPhone`) and Android Emulator (`goat-dev`) paired E2E (`scripts/mobile-paired-e2e.ts`) — verified via headless SwiftUI/AppKit and Robolectric Native Graphics Light + Dark Korean PNG captures + unit/integration suites; paired simulator/emulator E2E should run before opening a PR against `origin/goat2`.
- `NOT RUN:` Full workspace `cargo test --workspace` and full unfiltered `swift test` / `./gradlew testPreviewDebugUnitTest` (scoped to changed crate `goat2-client-core` and all affected mobile test suites).

---

## Phase D: Delivery
- Committed cleanly authored and signed off as `JUN <jun@lidgeai.com>`.
- Packaged verified git bundle (`feat/mobile-browser-sidechat-ux-parity`), `pr-body.md`, `SHA256SUMS`, and all 20 Light + Dark Korean PNG captures; cleaned `apps/mobile-ios/.build` and stopped Gradle daemon per `AGENTS.md` §8; worktree kept intact without pushing to `origin` or opening a PR.
