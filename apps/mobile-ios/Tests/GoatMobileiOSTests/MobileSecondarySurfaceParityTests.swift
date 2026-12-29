import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Regression & parity test suite for Unified Secondary-Surface Close Grammar, Remote Browser UX redesign,
/// and Side Chat UX redesign (1:1 mirrored on Android in `MobileSecondarySurfaceParityTest.kt`).
/// Also writes Light + Dark Korean headless PNG captures when `GOAT_SNAPSHOT_DIR` is set.
@MainActor
final class MobileSecondarySurfaceParityTests: XCTestCase {
    private static let fullCapabilities = RemoteBrowserCapabilities(
        previewFrames: true,
        liveControl: true,
        computerUseStop: true,
        canOperate: true
    )

    // MARK: - 1. RemoteBrowserTabClosability Truth Table

    func testRemoteBrowserTabClosabilityTruthTable() {
        let tabs = [
            RemoteBrowserTab(id: "tab-agent", owner: .agent),
            RemoteBrowserTab(id: "tab-person", owner: .person),
            RemoteBrowserTab(id: "tab-unknown", owner: .unknown),
        ]
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .closable
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-person", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .blockedPersonalPcTab
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-unknown", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        // Absent tab when host has not pushed an owner list yet -> closable (1:1 with Android Beta21 invariant)
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-7", tabs: [],
                ownersReady: false, unavailableReason: nil
            ),
            .closable
        )
        // Absent tab when owner list IS loaded -> unavailable
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-missing", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        // Non-browser surface or disconnected/read-only -> unavailable
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .desktop, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .viewOnly, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: .disconnected
            ),
            .unavailable
        )
    }

    // MARK: - 2. Safe Host URL Pill & External Link Formatting

    func testRemoteBrowserHostURLDisplayAndExternalURL() {
        XCTAssertEqual(RemoteBrowserHostURL.displayHost(from: "https://example.com/path?token=secret#frag"), "example.com")
        XCTAssertEqual(RemoteBrowserHostURL.displayHost(from: "http://localhost:3000/dashboard"), "localhost:3000")
        XCTAssertEqual(RemoteBrowserHostURL.displayHost(from: "https://trygoat.ai:443/app"), "trygoat.ai")
        XCTAssertNil(RemoteBrowserHostURL.displayHost(from: "javascript:alert(1)"))
        XCTAssertNil(RemoteBrowserHostURL.displayHost(from: "   "))
        XCTAssertNil(RemoteBrowserHostURL.displayHost(from: nil))
        XCTAssertEqual(
            RemoteBrowserHostURL.externalURL(from: "https://example.com/a")?.absoluteString,
            "https://example.com/a"
        )
        XCTAssertNil(RemoteBrowserHostURL.externalURL(from: "file:///etc/passwd"))
    }

    // MARK: - 3. Close All Agent Tabs (Skips Personal PC Tabs)

    func testCloseAllAgentTabsSkipsPersonalTabsAndKeepsRemainingOpen() async throws {
        let service = PreviewRemoteBrowserService()
        let viewModel = RemoteBrowserViewModel(
            service: service,
            threadId: "thr-close-all",
            sleep: { _ in await Task.yield() }
        )
        await viewModel.load()
        await waitUntilPolled("first frame") { viewModel.frame != nil }

        // Preview fixture has 2 agent tabs + 1 personal PC tab
        XCTAssertEqual(viewModel.tabs.map(\.owner), [.agent, .agent, .person])
        XCTAssertEqual(viewModel.agentTabs.count, 2)
        XCTAssertEqual(viewModel.activeTabClosability, .closable)

        let closed = await viewModel.closeAllAgentTabs()
        XCTAssertEqual(closed, 2)
        XCTAssertEqual(viewModel.tabs.map(\.owner), [.person])
        XCTAssertFalse(viewModel.closedLastTab, "personal PC tab remains open so sheet should stay open")
        XCTAssertEqual(viewModel.activeTabClosability, .blockedPersonalPcTab)
        XCTAssertTrue(viewModel.showsTabsSheetTrigger, "tabs sheet trigger stays discoverable for personal PC tab")
        viewModel.teardown()
    }

    func testCloseAllAgentTabsAllClosedSetsClosedLastTabAndFailureReportsError() async throws {
        // 1. Agent-only list: closing all sets closedLastTab = true
        let agentOnly = PreviewRemoteBrowserService(tabs: [
            RemoteBrowserTab(id: "tab-a1", owner: .agent),
            RemoteBrowserTab(id: "tab-a2", owner: .agent),
        ])
        let vm1 = RemoteBrowserViewModel(service: agentOnly, threadId: "thr-all-closed", sleep: { _ in await Task.yield() })
        await vm1.load()
        await waitUntilPolled("first frame") { vm1.frame != nil }
        let closed = await vm1.closeAllAgentTabs()
        XCTAssertEqual(closed, 2)
        XCTAssertTrue(vm1.tabs.isEmpty)
        XCTAssertTrue(vm1.closedLastTab)
        XCTAssertNil(vm1.errorMessage)
        vm1.teardown()

        // 2. Failure during closeAllAgentTabs sets errorMessage and keeps closedLastTab = false
        let failing = PreviewRemoteBrowserService(tabs: [
            RemoteBrowserTab(id: "tab-f1", owner: .agent),
            RemoteBrowserTab(id: "tab-f2", owner: .agent),
        ])
        await failing.setFailsCloseTab(true)
        let vm2 = RemoteBrowserViewModel(service: failing, threadId: "thr-close-fail", sleep: { _ in await Task.yield() })
        await vm2.load()
        await waitUntilPolled("first frame") { vm2.frame != nil }
        let failedClosed = await vm2.closeAllAgentTabs()
        XCTAssertEqual(failedClosed, 0)
        XCTAssertNotNil(vm2.errorMessage)
        XCTAssertFalse(vm2.closedLastTab)
        XCTAssertEqual(vm2.tabs.count, 2)
        vm2.teardown()
    }

    func testSingleCloseTabClearsKnownURLAndRefusesViewOnly() async throws {
        let service = PreviewRemoteBrowserService(tabs: [
            RemoteBrowserTab(id: "tab-a1", owner: .agent),
            RemoteBrowserTab(id: "tab-a2", owner: .agent),
        ])
        let vm = RemoteBrowserViewModel(service: service, threadId: "thr-single-close", sleep: { _ in await Task.yield() })
        await vm.load()
        await waitUntilPolled("first frame") { vm.frame != nil }
        vm.recordKnownURL("https://trygoat.ai/secret-path", for: "tab-a1")
        XCTAssertEqual(vm.activeTabDisplayHost, "trygoat.ai")
        XCTAssertTrue(vm.canCloseActiveTab)

        let closed = await vm.closeTab("tab-a1")
        XCTAssertTrue(closed)
        XCTAssertNil(vm.knownURLsByTabId["tab-a1"], "closed tab URL must not linger in memory")

        // View-only access must refuse closeTab
        let viewOnlyService = PreviewRemoteBrowserService(
            tabs: [RemoteBrowserTab(id: "tab-v1", owner: .agent)],
            liveAccess: .viewOnly
        )
        let viewOnlyVm = RemoteBrowserViewModel(service: viewOnlyService, threadId: "thr-view-only", sleep: { _ in await Task.yield() })
        await viewOnlyVm.load()
        await waitUntilPolled("view only frame") { viewOnlyVm.frame != nil }
        XCTAssertFalse(viewOnlyVm.canCloseActiveTab)
        let refused = await viewOnlyVm.closeTab("tab-v1")
        XCTAssertFalse(refused)
        vm.teardown()
        viewOnlyVm.teardown()
    }

    // MARK: - 4. Known URL Tracking & Stale Invalidation

    func testKnownURLTrackingInvalidatesOnHistoryPointerAndAgentStep() async throws {
        let service = PreviewRemoteBrowserService()
        let viewModel = RemoteBrowserViewModel(
            service: service,
            threadId: "thr-known-url",
            sleep: { _ in await Task.yield() }
        )
        await viewModel.load()
        await waitUntilPolled("first frame") { viewModel.frame != nil }

        // View mode initially has no host URL -> pill stays silent (PHIL-02)
        XCTAssertNil(viewModel.activeTabDisplayHost)
        XCTAssertFalse(viewModel.showsInteractiveAddressBar)

        _ = await viewModel.takeControl()
        XCTAssertTrue(viewModel.showsInteractiveAddressBar)

        viewModel.addressDraft = "https://trygoat.ai/docs/mobile"
        await viewModel.submitAddress()
        XCTAssertEqual(viewModel.activeTabDisplayHost, "trygoat.ai")

        // Back invalidates stale locally tracked URL
        viewModel.goBack()
        XCTAssertNil(viewModel.activeTabDisplayHost)

        // Forward invalidates stale locally tracked URL
        viewModel.addressDraft = "https://trygoat.ai/docs/forward"
        await viewModel.submitAddress()
        XCTAssertEqual(viewModel.activeTabDisplayHost, "trygoat.ai")
        viewModel.goForward()
        XCTAssertNil(viewModel.activeTabDisplayHost)

        // Re-navigate then tap in viewport -> invalidates stale URL
        viewModel.addressDraft = "http://localhost:3000/preview"
        await viewModel.submitAddress()
        XCTAssertEqual(viewModel.activeTabDisplayHost, "localhost:3000")
        XCTAssertTrue(viewModel.handle(.click(x: 100, y: 100, clickCount: 1), containerSize: CGSize(width: 390, height: 300)))
        XCTAssertNil(viewModel.activeTabDisplayHost)

        // Agent step running transition -> invalidates stale URL
        await service.setAgentActivity(.init(stepRunning: false, emergencyStopped: false))
        await waitUntilPolled("agent idle") { !viewModel.agentActivity.stepRunning }
        viewModel.recordKnownURL("https://trygoat.ai/agent-step", for: viewModel.activeTabId)
        XCTAssertEqual(viewModel.activeTabDisplayHost, "trygoat.ai")
        await service.setAgentActivity(.init(stepRunning: true, emergencyStopped: false))
        await waitUntilPolled("agent step running") { viewModel.agentActivity.stepRunning }
        XCTAssertNil(viewModel.activeTabDisplayHost)
        viewModel.teardown()
    }

    // MARK: - 5. Viewport Zoom Math & Inverse Coordinates

    func testViewportZoomClampingDoubleTapAndInverseCoordinates() {
        let box = CGSize(width: 400, height: 300)
        XCTAssertFalse(RemoteBrowserViewportZoomState.identity.showsResetChip)

        let zoomed = RemoteBrowserViewportZoomState.identity.toggledDoubleTap(
            at: CGPoint(x: 200, y: 150), in: box
        )
        XCTAssertEqual(zoomed.scale, RemoteBrowserViewportZoomState.doubleTapScale, accuracy: 0.001)
        XCTAssertTrue(zoomed.showsResetChip)
        XCTAssertEqual(zoomed.zoomPercentLabel, "220%")

        // Double tap again resets to 1.0x
        XCTAssertEqual(zoomed.toggledDoubleTap(at: CGPoint(x: 200, y: 150), in: box), .identity)

        // Clamp max scale & offset
        let over = RemoteBrowserViewportZoomState.clamped(
            scale: 10.0, offset: CGSize(width: 9999, height: -9999), in: box
        )
        XCTAssertEqual(over.scale, 4.0, accuracy: 0.001)
        XCTAssertEqual(over.offset.width, 600, accuracy: 0.001)
        XCTAssertEqual(over.offset.height, -450, accuracy: 0.001)

        // Exact inverse mapping: scale=2, offset=(+40, -20), container=(400, 300)
        // content (250, 180) -> screen = (200 + 50*2 + 40, 150 + 30*2 - 20) = (340, 190)
        let state = RemoteBrowserViewportZoomState.clamped(
            scale: 2.0, offset: CGSize(width: 40, height: -20), in: box
        )
        let mapped = state.inversePoint(CGPoint(x: 340, y: 190), in: box)
        XCTAssertEqual(mapped.x, 250, accuracy: 0.01)
        XCTAssertEqual(mapped.y, 180, accuracy: 0.01)
    }

    // MARK: - 6. Reversible Floating Browser Card Dismissals

    func testBrowserFloatDismissalsAreReversibleViaUnhideAll() {
        let dismissals = RemoteBrowserFloatDismissals()
        let key = "mac-1|thr-1"
        XCTAssertFalse(dismissals.hasHiddenTabs(in: key, activeTabIds: ["tab-1"]))

        dismissals.hide(tabId: "tab-1", in: key)
        XCTAssertTrue(dismissals.hasHiddenTabs(in: key, activeTabIds: ["tab-1", "tab-2"]))
        XCTAssertFalse(dismissals.hasHiddenTabs(in: key, activeTabIds: ["tab-2"]))

        dismissals.unhideAll(in: key)
        XCTAssertFalse(dismissals.hasHiddenTabs(in: key, activeTabIds: ["tab-1", "tab-2"]))
        XCTAssertTrue(dismissals.hiddenTabs(in: key).isEmpty)
    }

    // MARK: - 7. Archived Side Chats Sorting Parity (Matches Rust `archived_side_chats`)

    func testArchivedSideChatIDsMatchRustGoldenVectors() {
        let cards: [FfiSideChatCard] = [
            FfiSideChatCard(id: "sc-open", machine: "m1", sideChatOf: "parent", isArchived: false, hasConversation: true, createdMs: 100, state: .idle, updatedMs: 500),
            FfiSideChatCard(id: "sc-old", machine: "m1", sideChatOf: "parent", isArchived: true, hasConversation: true, createdMs: 100, state: .idle, updatedMs: 200),
            FfiSideChatCard(id: "sc-new", machine: "m1", sideChatOf: "parent", isArchived: true, hasConversation: true, createdMs: 150, state: .idle, updatedMs: 400),
            FfiSideChatCard(id: "sc-tie-a", machine: "m1", sideChatOf: "parent", isArchived: true, hasConversation: true, createdMs: 100, state: .idle, updatedMs: 300),
            FfiSideChatCard(id: "sc-tie-b", machine: "m1", sideChatOf: "parent", isArchived: true, hasConversation: true, createdMs: 100, state: .idle, updatedMs: 300),
            FfiSideChatCard(id: "sc-other-machine", machine: "m2", sideChatOf: "parent", isArchived: true, hasConversation: true, createdMs: 999, state: .idle, updatedMs: 999),
            FfiSideChatCard(id: "sc-other-parent", machine: "m1", sideChatOf: "other", isArchived: true, hasConversation: true, createdMs: 999, state: .idle, updatedMs: 999),
        ]
        XCTAssertEqual(
            ThreadSideChats.archivedIDs(parentID: "parent", machine: "m1", cards: cards),
            ["sc-new", "sc-tie-b", "sc-tie-a", "sc-old"]
        )
        XCTAssertEqual(
            ThreadSideChats.archivedIDs(parentID: "   ", machine: "m1", cards: cards),
            []
        )
    }

    // MARK: - 8. Side Chat Header Budget (Narrow Widths & Accessibility)

    func testSideChatHeaderBudgetNeverExceedsUsableWidth() {
        XCTAssertFalse(ThreadSideChatHeaderBudget.showsLabeledFinish(usableWidth: 320, isAccessibilitySize: false))
        XCTAssertTrue(ThreadSideChatHeaderBudget.showsLabeledFinish(usableWidth: 375, isAccessibilitySize: false))
        XCTAssertTrue(ThreadSideChatHeaderBudget.showsLabeledFinish(usableWidth: 390, isAccessibilitySize: false))
        XCTAssertFalse(ThreadSideChatHeaderBudget.showsLabeledFinish(usableWidth: 430, isAccessibilitySize: true))

        for width in [CGFloat(320), 375, 390, 430] {
            for accessibility in [false, true] {
                let cluster = ThreadSideChatHeaderBudget.trailingClusterWidth(
                    hasFinish: true, hasOverflowMenu: true, usableWidth: width, isAccessibilitySize: accessibility
                )
                let title = ThreadSideChatHeaderBudget.titleWidth(
                    usableWidth: width, hasFinish: true, hasOverflowMenu: true, isAccessibilitySize: accessibility
                )
                XCTAssertGreaterThanOrEqual(title, 36, "width=\(width) ax=\(accessibility)")
                XCTAssertLessThan(
                    ThreadHeaderCompactBudget.backButton + title + cluster,
                    width,
                    "header items must stay strictly inside width=\(width) ax=\(accessibility)"
                )
            }
        }
    }

    // MARK: - 9. Side Chat Draft Preservation & Delete/Archive Routing

    func testSideChatRoutedDestinationsExposeDeleteAndPreserveParentNavigation() async throws {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in Text("thread") }
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let client = PreviewGoatCoreClient()
        let mainRef = GoatThreadRef(environmentId: "mac-1", threadId: "thr-main")
        let sideRef = GoatThreadRef(environmentId: "mac-1", threadId: "thr-side")
        nav.navigate(.thread(.existing(mainRef)))
        nav.navigate(.thread(.existing(sideRef)))

        let destinations = ThreadChromeDestinations.routed(through: nav, thread: sideRef, client: client)
        XCTAssertNotNil(destinations.deleteSideChat)
        XCTAssertNotNil(destinations.archiveSideChat)
        XCTAssertNotNil(destinations.backToMainThread)
        XCTAssertTrue(destinations.available.contains(.deleteSideChat))

        // Draft store preserves side chat draft independently across back/collapse/reopen
        let scratchURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("side-chat-draft-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: scratchURL) }
        let drafts = ComposerDraftStore(fileURL: scratchURL, scheduler: { _, work in work() }, backgroundIO: false)
        let sideKey = ComposerDraftStore.key(environmentID: sideRef.environmentId, threadID: sideRef.threadId)
        drafts.setDraft("사이드 채팅에서 작성 중이던 메모", attachments: [], for: sideKey)
        destinations.backToMainThread?()
        await waitUntilPolled("pop back to parent thread") {
            nav.path == [.thread(.existing(mainRef))]
        }
        XCTAssertEqual(nav.path, [.thread(.existing(mainRef))])
        XCTAssertEqual(drafts.draft(for: sideKey)?.text, "사이드 채팅에서 작성 중이던 메모")
    }

    // MARK: - 10. Unified Close Grammar Source Guardrails

    func testUnifiedSecondarySurfaceCloseGrammarSourceGuards() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let browserScreen = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/LiveView/RemoteBrowser/RemoteBrowserScreenView.swift"),
            encoding: .utf8
        )
        let devicePreview = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/LiveView/DevicePreview/DevicePreviewScreenView.swift"),
            encoding: .utf8
        )
        let terminal = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/DevTools/Terminal/TerminalView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(browserScreen.contains("\"chevron.down\""), "Browser dismiss must use chevron.down")
        XCTAssertTrue(devicePreview.contains("\"chevron.down\""), "Device Preview dismiss must use chevron.down")
        XCTAssertTrue(terminal.contains("\"power\""), "Terminal close action must use explicit power icon")

        let viewport = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/LiveView/RemoteBrowser/RemoteBrowserViewportView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(viewport.contains("remoteScrollPan"), "UIKit multi-touch overlay must support 1-finger Direct Control scroll")
        XCTAssertTrue(viewport.contains("onRemotePanChanged"), "1-finger Direct Control pan must forward to RemoteBrowserGestureInterpreter")

        // Verify Side Chat Header trailing visual order matches Android: [✓ 끝내기, ⋯]
        let sideSnapshot = ThreadChromeSnapshot(
            threadID: "thr-side",
            sideChat: .sideChat(hasParent: true, canArchive: true, subtitle: "메인 · 작업 중")
        )
        let sideItems = ThreadHeaderLogic.items(
            snapshot: sideSnapshot,
            layout: .phone,
            available: [.archiveSideChat, .backToMainThread, .deleteSideChat]
        )
        XCTAssertEqual(ThreadHeaderToolbar.visualTrailingItems(from: sideItems), [.sideChatFinish, .threadActions])
    }

    // MARK: - 11. Light & Dark Headless Visual Verification Captures (Opt-In via GOAT_SNAPSHOT_DIR)

    func testRenderSecondarySurfacesLightAndDark() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write secondary-surface UX evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let ko = Locale(identifier: "ko_KR")

        let palettes: [(String, GoatColorPalette, ColorScheme)] = [
            ("light", .light, .light),
            ("dark", .dark, .dark),
        ]

        for (mode, palette, scheme) in palettes {
            // A. Remote Browser View Mode (dark canvas + known host pill + Take Control + Close Tab + Tabs N)
            let viewService = PreviewRemoteBrowserService()
            let viewModel = RemoteBrowserViewModel(service: viewService, threadId: "thr-snap-view")
            await viewModel.load()
            await waitUntilPolled("view frame") { viewModel.frame != nil }
            viewModel.recordKnownURL("https://trygoat.ai/docs/mobile", for: viewModel.activeTabId)
            try writePNG(
                try render(
                    RemoteBrowserScreenView(viewModel: viewModel, onClose: {}, managesLifecycle: false)
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                        .environment(\.locale, ko)
                        .environment(\.remoteBrowserHeadlessRender, true)
                        .frame(width: 390, height: 844),
                    scheme: scheme, name: "ios-remote-browser-view-\(mode)"
                ),
                to: directory.appendingPathComponent("ios-remote-browser-view-\(mode).png")
            )

            // B. Remote Browser Direct Control Mode (hosted render so horizontal RemoteBrowserKeyRow renders visibly)
            _ = await viewModel.takeControl()
            try writePNG(
                try renderHosted(
                    RemoteBrowserScreenView(viewModel: viewModel, onClose: {}, managesLifecycle: false)
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                        .environment(\.locale, ko)
                        .environment(\.remoteBrowserHeadlessRender, true),
                    size: CGSize(width: 390, height: 844),
                    scheme: scheme, name: "ios-remote-browser-control-\(mode)"
                ),
                to: directory.appendingPathComponent("ios-remote-browser-control-\(mode).png")
            )

            // C. Remote Browser Tabs Management Sheet (Agent tabs + Personal PC tab explainer + Close All)
            try writePNG(
                try renderHosted(
                    RemoteBrowserTabsSheet(viewModel: viewModel)
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                        .environment(\.locale, ko),
                    size: CGSize(width: 390, height: 520),
                    scheme: scheme, name: "ios-remote-browser-tabs-sheet-\(mode)"
                ),
                to: directory.appendingPathComponent("ios-remote-browser-tabs-sheet-\(mode).png")
            )
            viewModel.teardown()

            // D. Side Chats Sheet (active + expanded archived disclosure)
            let active1 = makeSummary(id: "sc-1", title: "브라우저 닫기 UX 정리", state: .running)
            let active2 = makeSummary(id: "sc-2", title: "안드로이드 제스처 확인", state: .idle, unread: 1)
            let archived1 = makeSummary(id: "sc-3", title: "이전 줌 좌표 계산 메모", state: .idle, archived: true)
            let chats = ThreadSideChats(threads: [active1, active2], state: .working, archivedThreads: [archived1])
            try writePNG(
                try renderHosted(
                    ThreadSideChatsSheet(
                        chats: chats,
                        onOpen: { _ in },
                        onStart: {},
                        canManage: true,
                        onArchive: { _ in },
                        onUnarchive: { _ in },
                        onDelete: { _ in },
                        initialShowsArchived: true
                    )
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .environment(\.locale, ko),
                    size: CGSize(width: 390, height: 540),
                    scheme: scheme, name: "ios-side-chats-sheet-\(mode)"
                ),
                to: directory.appendingPathComponent("ios-side-chats-sheet-\(mode).png")
            )

            // E. Side Chat Header Bar (production visualTrailingItems order `[ ✓ 끝내기, ⋯ ]` + circular `v` plate)
            let sideSnap = ThreadChromeSnapshot(
                threadID: "thr-side",
                sideChat: .sideChat(hasParent: true, canArchive: true, subtitle: "메인 스레드 · 작업 중")
            )
            let visualOrder = ThreadHeaderToolbar.visualTrailingItems(
                from: ThreadHeaderLogic.items(
                    snapshot: sideSnap,
                    layout: .phone,
                    available: [.archiveSideChat, .backToMainThread, .deleteSideChat]
                )
            )
            let headerSample = VStack(spacing: 0) {
                HStack(spacing: 8) {
                    ThreadSideChatCollapseButton(tint: palette.foreground.color, label: "메인 스레드로 돌아가기", action: {})
                        .background(palette.card.color, in: Circle())
                        .overlay(Circle().strokeBorder(palette.border.color, lineWidth: 0.5))
                    ThreadCompactTitle(
                        title: "사이드 채팅",
                        subtitle: "메인 스레드 · 작업 중",
                        width: ThreadSideChatHeaderBudget.titleWidth(
                            usableWidth: 390, hasFinish: true, hasOverflowMenu: true, isAccessibilitySize: false
                        )
                    )
                    Spacer(minLength: 0)
                    HStack(spacing: 4) {
                        ForEach(visualOrder) { item in
                            if case .sideChatFinish = item {
                                ThreadSideChatFinishButton(
                                    showLabel: true,
                                    tint: palette.foreground.color,
                                    label: "끝내기",
                                    accessibilityLabelText: "사이드 채팅 끝내기 및 보관",
                                    action: {}
                                )
                            } else {
                                Image(systemName: ThreadHeaderToolbar.symbol(for: item))
                                    .font(.system(size: 15, weight: .medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .frame(width: 34, height: 44)
                            }
                        }
                    }
                    .padding(.horizontal, 6)
                    .background(palette.card.color, in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: 0.5))
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(palette.screen.color)
                Divider()
                Spacer(minLength: 0)
            }
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.locale, ko)
            .frame(width: 390, height: 180)
            try writePNG(
                try render(headerSample, scheme: scheme, name: "ios-side-chat-header-\(mode)"),
                to: directory.appendingPathComponent("ios-side-chat-header-\(mode).png")
            )
        }
    }

    private func makeSummary(
        id: String,
        title: String,
        state: ThreadRunState,
        unread: Int = 0,
        archived: Bool = false
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: "goat2",
            machineName: "mbp-hub",
            previewText: "",
            runState: state,
            unreadCount: unread,
            isPinned: false,
            isArchived: archived,
            isOwnedAgent: true,
            machineID: "mbp-hub",
            sideChatOfThreadID: "thr-main"
        )
    }

    private func writePNG(_ image: CGImage, to url: URL) throws {
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        XCTAssertGreaterThan(image.width, 0)
    }

    private func renderHosted<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, name: String) throws -> CGImage {
        #if canImport(UIKit)
        return try render(view.frame(width: size.width, height: size.height), scheme: scheme, name: name)
        #elseif canImport(AppKit)
        let hosting = NSHostingView(rootView: view.frame(width: size.width, height: size.height))
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        hosting.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: CGRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        window.layoutIfNeeded()
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
        hosting.layoutSubtreeIfNeeded()
        guard let rep = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else {
            throw XCTSkip("bitmapImageRepForCachingDisplay unavailable for \(name)")
        }
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        window.orderOut(nil)
        return try XCTUnwrap(rep.cgImage, "renderHosted \(name)")
        #else
        return try render(view.frame(width: size.width, height: size.height), scheme: scheme, name: name)
        #endif
    }

    private func render<V: View>(_ view: V, scheme: ColorScheme, name: String) throws -> CGImage {
        #if canImport(UIKit)
        let size = CGSize(width: 390, height: 844)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.25))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
            controller.view.layer.render(in: context.cgContext)
        }
        window.isHidden = true
        return try XCTUnwrap(image.cgImage, "render \(name)")
        #else
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        return try XCTUnwrap(renderer.cgImage, "render \(name)")
        #endif
    }
}
