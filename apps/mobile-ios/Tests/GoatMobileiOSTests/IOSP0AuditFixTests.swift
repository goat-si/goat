import CoreGraphics
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// iOS P0 UX audit fixes: zoomable sent media (P0-07), the browser float's local hide and agent-only card (P0-2, P0-4),
/// the dictation Cancel/Confirm gap (P0-03), charts that let the feed scroll (P0-16), the terminal's swipe back (P0-17) and
/// the artifact viewer's machine name (P0-12).
@MainActor
final class IOSP0AuditFixTests: XCTestCase {
    private struct BytesLoader: SentAttachmentLoading {
        let bytes: [String: Data]
        func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
            guard let data = bytes[attachment.id] else { throw URLError(.fileDoesNotExist) }
            return data
        }
    }

    private static func source(_ relative: String) throws -> String {
        try String(contentsOf: NativeDesignGateTests.sourcesDirectory.appendingPathComponent(relative), encoding: .utf8)
    }

    // MARK: P0-07 sent photos and generated images open the zoomable viewer

    func testSentImagesBecomeZoomableViewerPagesInMessageOrder() async throws {
        let thread = GoatThreadRef(environmentId: "env-p007", threadId: "thr-p007-\(UUID().uuidString)")
        let first = ThreadMessageAttachment(id: "img-1", kind: .image, name: "beach.jpg", mimeType: "image/jpeg", sizeBytes: 10)
        let document = ThreadMessageAttachment(id: "doc-1", kind: .file, name: "notes.pdf", mimeType: "application/pdf", sizeBytes: 10)
        let second = ThreadMessageAttachment(id: "img-2", kind: .image, name: "cat.png", mimeType: "image/png", sizeBytes: 10)
        let loader = BytesLoader(bytes: ["img-1": Data([1, 2, 3]), "img-2": Data([4, 5])])

        let items = SentMediaPresentation.viewerItems([first, document, second], loader: loader, thread: thread)
        XCTAssertEqual(items.map(\.id), [0, 1])
        XCTAssertEqual(items.map(\.title), ["beach.jpg", "cat.png"])
        XCTAssertEqual(items.map(\.kind), [.image, .image])
        XCTAssertEqual(items.map(\.page), [.image, .image], "pages draw in the zoomable image page")
        guard case .deferred(let source) = items[1].source else { return XCTFail("Expected a deferred source") }
        XCTAssertTrue(source.key.hasSuffix("|img-2"))
        XCTAssertEqual(source.fileName, "cat.png")
        let bytes = try await source.load()
        XCTAssertEqual(bytes, Data([4, 5]))

        XCTAssertEqual(SentMediaPresentation.viewerIndex(of: "img-2", in: [first, document, second]), 1)
        XCTAssertEqual(SentMediaPresentation.viewerIndex(of: "doc-1", in: [first, document, second]), 0)
    }

    func testEveryImageEntryPointUsesAZoomableSurface() throws {
        let attachments = try Self.source("Features/Threads/Detail/ThreadMessageAttachmentsView.swift")
        XCTAssertTrue(attachments.contains("SentImageViewer(attachments: attachments"), "a sent photo opens the media viewer")
        let generated = try Self.source("Features/Threads/Detail/ThreadMediaGenCardView.swift")
        XCTAssertTrue(generated.contains("SentImageViewer("), "a generated image opens the media viewer")
        XCTAssertFalse(generated.contains("SentMediaGallery("), "the unzoomable page gallery is for documents only")
        let destination = try Self.source("Features/Threads/Detail/SentAttachmentDestination.swift")
        XCTAssertTrue(destination.contains("ThreadZoomableContent {"), "the attachment screen's picture zooms")
    }

    // MARK: P0-2 / P0-4 browser float

    func testFloatShowsOnlyAgentTabsAsOneCardWithACount() {
        var model = RemoteBrowserThreadFloatModel()
        var input = RemoteBrowserThreadFloatInput(threadKey: "float")
        input.tabs = [.init(id: "mine", owner: .person), .init(id: "a1", owner: .agent),
                      .init(id: "a2", owner: .agent), .init(id: "a3", owner: .agent)]
        model.update(input)
        XCTAssertEqual(model.cards.map(\.tabId), ["a1", "a2", "a3"], "the person's own tab never shows")
        XCTAssertEqual(model.visibleCard?.tabId, "a1")
        XCTAssertEqual(model.overflowCount, 2)

        input.hidden = ["a1"]
        model.update(input)
        XCTAssertEqual(model.visibleCard?.tabId, "a2")
        XCTAssertEqual(model.overflowCount, 1)

        input.tabs = [.init(id: "mine", owner: .person)]
        model.update(input)
        XCTAssertNil(model.visibleCard, "only the person's tab is open: no card")
        XCTAssertEqual(model.overflowCount, 0)
    }

    func testFloatHideKeepsTheTabOpenAndLastsForTheSession() async throws {
        let service = PreviewRemoteBrowserService()
        let dismissals = RemoteBrowserFloatDismissals()
        let feeder = LiveBrowserFloatFeeder(service: service, threadId: "thr-float", dismissals: dismissals, dismissalKey: "env|thr-float")
        feeder.start()
        try await poll("agent card") { feeder.model.visibleCard != nil }
        XCTAssertEqual(feeder.model.visibleCard?.tabId, "tab-agent-1")
        XCTAssertEqual(feeder.model.overflowCount, 1, "two agent tabs, the person's tab not counted")

        feeder.hide(tabId: "tab-agent-1")
        XCTAssertEqual(feeder.model.visibleCard?.tabId, "tab-agent-2")
        XCTAssertEqual(feeder.model.overflowCount, 0)
        let closed = await service.closedTabIDs()
        XCTAssertEqual(closed, [], "hiding never closes the tab on the computer")
        feeder.stop()

        let reopened = LiveBrowserFloatFeeder(service: service, threadId: "thr-float", dismissals: dismissals, dismissalKey: "env|thr-float")
        reopened.start()
        try await poll("card after reopening") { reopened.model.visibleCard != nil }
        XCTAssertEqual(reopened.model.visibleCard?.tabId, "tab-agent-2", "a hidden preview stays hidden when the thread reopens")
        reopened.stop()
    }

    func testFloatPlaceholderGlyph() {
        XCTAssertEqual(RemoteBrowserFloatFrameImage.placeholderSymbol(masked: false), "globe")
        XCTAssertEqual(RemoteBrowserFloatFrameImage.placeholderSymbol(masked: true), "lock.fill")
    }

    func testLiveViewClosesOnlyAgentTabsAndAsksFirst() async throws {
        let service = PreviewRemoteBrowserService()
        let vm = RemoteBrowserViewModel(service: service, threadId: "thr-close-agent", surface: .browser)
        await vm.load()
        try await poll("tabs") { vm.tabs.count == 3 }
        XCTAssertTrue(RemoteBrowserViewModel.isAgentTab("tab-agent-1", in: vm.tabs))
        XCTAssertFalse(RemoteBrowserViewModel.isAgentTab("tab-person-1", in: vm.tabs))
        XCTAssertFalse(RemoteBrowserViewModel.isAgentTab(nil, in: vm.tabs))
        let refused = await vm.closeTab("tab-person-1")
        XCTAssertFalse(refused, "the person's own tab is never closed from the phone")
        let closed = await service.closedTabIDs()
        XCTAssertEqual(closed, [])
        vm.teardown()

        let screen = try Self.source("Features/LiveView/RemoteBrowser/RemoteBrowserScreenView.swift")
        XCTAssertTrue(screen.contains(".confirmationDialog("), "Close tab asks before it closes the tab on the computer")
        XCTAssertTrue(screen.contains("confirmsCloseTab = true"))
        let float = try Self.source("Features/LiveView/RemoteBrowser/RemoteBrowserThreadFloat.swift")
        let overlay = try Self.source("Features/LiveView/Overlay/LiveBrowserFloatOverlay.swift")
        XCTAssertFalse(float.contains("closeTab"), "the float never closes a tab")
        XCTAssertFalse(overlay.contains("closeTab"), "the float never closes a tab")
    }

    // MARK: P0-03 dictation Cancel and Confirm

    func testDictationCancelAndConfirmAreApartAndDistinct() throws {
        XCTAssertGreaterThanOrEqual(ComposerDictationLayout.cancelConfirmSpacing, 12)
        XCTAssertLessThan(ComposerDictationLayout.confirmDiameter, GoatTokens.Layout.minTouchTarget, "the disc sits inside its 44 pt area")
        let control = try Self.source("Features/Threads/Detail/ComposerDictationControl.swift")
        XCTAssertTrue(control.contains("ComposerDictationLayout.cancelConfirmSpacing"))
        XCTAssertTrue(control.contains("tint: palette.iconMuted.color, action: onCancel"), "Cancel is the quiet mark")
    }

    // MARK: P0-16 charts let the transcript scroll

    func testChartScrubStartsOnlyOnSidewaysDrags() {
        XCTAssertFalse(NativeChartScrub.beginsScrub(velocity: .zero, translation: CGPoint(x: 2, y: 30)))
        XCTAssertFalse(NativeChartScrub.beginsScrub(velocity: CGPoint(x: 10, y: -400), translation: CGPoint(x: 12, y: 3)),
                       "a fast vertical flick scrolls even if the first points wobble sideways")
        XCTAssertFalse(NativeChartScrub.beginsScrub(velocity: .zero, translation: CGPoint(x: 10, y: 10)))
        XCTAssertTrue(NativeChartScrub.beginsScrub(velocity: .zero, translation: CGPoint(x: 24, y: 4)))
        XCTAssertTrue(NativeChartScrub.beginsScrub(velocity: CGPoint(x: -300, y: 40), translation: .zero))
    }

    func testNoChartTakesEveryTouch() throws {
        for file in ["NativeChartCardView.swift", "NativeChartCardView+Plots.swift", "NativeChartCardView+Scatter.swift"] {
            let text = try Self.source("Features/RichContent/Renderers/" + file)
            XCTAssertFalse(text.contains("DragGesture(minimumDistance: 0)"), "\(file) must not claim vertical drags from the feed")
        }
    }

    // MARK: P0-17 terminal swipe back

    func testTerminalLeavesTheLeadingEdgeToSwipeBack() throws {
        XCTAssertTrue(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: 4, windowWidth: 390, isRightToLeft: false))
        XCTAssertTrue(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: 23.5, windowWidth: 390, isRightToLeft: false))
        XCTAssertFalse(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: 24, windowWidth: 390, isRightToLeft: false))
        XCTAssertFalse(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: 200, windowWidth: 390, isRightToLeft: false))
        XCTAssertTrue(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: 380, windowWidth: 390, isRightToLeft: true))
        XCTAssertFalse(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: 4, windowWidth: 390, isRightToLeft: true))
        XCTAssertFalse(GoatTerminalEdgeSwipe.yieldsToBackSwipe(startX: .nan, windowWidth: 390, isRightToLeft: false))
        let core = try Self.source("Features/DevTools/Terminal/GoatTerminalCoreView.swift")
        XCTAssertTrue(core.contains("scrollPanGesture.delegate = self"))
        let pinch = try Self.source("Features/DevTools/Terminal/GoatTerminalCoreView+Pinch.swift")
        XCTAssertTrue(pinch.contains("GoatTerminalEdgeSwipe.yieldsToBackSwipe("))
    }

    // MARK: P0-12 artifact viewer machine name

    func testArtifactViewerShowsTheMachineNameNotItsID() {
        let id = "6f1c2a9e-0d4b-4e7a-9b1f-3c5d7e9a1b2c"
        let machine = MachineSummary(id: id, name: "Jun's Mac Studio", transportLabel: "LAN", status: .online, activeThreadCount: 0)
        let fromID = GoatBotArtifactRef(artifactID: "a", title: "A", version: nil, machineLabel: id, machineID: id)
        XCTAssertEqual(GoatBotRouteScreen.artifactMachineLabel(fromID, machine: machine), "Jun's Mac Studio")
        let unnamed = MachineSummary(id: id, name: " ", transportLabel: "LAN", status: .online, activeThreadCount: 0)
        XCTAssertEqual(GoatBotRouteScreen.artifactMachineLabel(fromID, machine: unnamed), "", "an id is never a name")
        let labelled = GoatBotArtifactRef(artifactID: "a", title: "A", version: nil, machineLabel: "studio", machineID: id)
        XCTAssertEqual(GoatBotRouteScreen.artifactMachineLabel(labelled, machine: unnamed), "studio")

        let decoded = GoatBotPageProjection.decodeArtifactRef(["artifactId": "a", "environmentId": id], defaultMachineID: nil)
        XCTAssertEqual(decoded?.machineID, id)
        XCTAssertEqual(decoded?.machineLabel, "", "a decoded artifact without a label does not use its machine id as one")
    }

    private func poll(_ what: String, timeout: TimeInterval = 10, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition() {
            guard Date() < deadline else { return XCTFail("Timed out waiting for \(what)") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }
}
