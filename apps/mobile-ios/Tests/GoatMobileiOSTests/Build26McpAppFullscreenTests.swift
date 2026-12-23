#if canImport(WebKit)
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// GP-10: an MCP app opens full screen from its button or by its own request, and comes back to the feed.
@MainActor
final class Build26McpAppFullscreenTests: XCTestCase {
    @MainActor
    private final class Screen {
        var isAvailable = true
        var opens = true
        var opened = 0
        var closed = 0
        var value: ThreadMcpAppScreen {
            ThreadMcpAppScreen(isAvailable: { self.isAvailable }, open: { self.opened += 1; return self.opens }, close: { self.closed += 1 })
        }
    }

    /// Refuses a cancelled request, as the live client does.
    private struct CancellableClient: GoatCoreMcpAppClient {
        let base = PreviewGoatCoreClient()
        func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
            try await base.mcpAppRequest(target, request)
        }
        func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
            try Task.checkCancellation()
            return GoatMcpAppAssetURL(url: URL(string: "https://127.0.0.1:9/app.html")!, expiresAt: Date().addingTimeInterval(600))
        }
        func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
            try await base.mcpAppToolCall(threadID: threadID, environmentID: environmentID, itemID: itemID, runID: runID)
        }
    }

    private func runtime(_ screen: Screen, mode: ThreadMcpAppDisplayMode = .inline, live: Bool = false) async throws -> ThreadMcpAppRuntime {
        let client = PreviewGoatCoreClient()
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await model.load()
        let detail = try await client.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        let reference = try XCTUnwrap(detail.feed?.entries.compactMap { entry -> GoatMcpAppReference? in
            guard case .item(let item) = entry, case .mcpApp(_, _, let reference) = item.content else { return nil }
            return reference
        }.first)
        let runtime = ThreadMcpAppRuntime(client: live ? CancellableClient() : client, viewModel: model, environmentID: nil, reference: reference,
                                          slotID: "b26-\(UUID().uuidString)", openURL: { _ in false })
        runtime.displayMode = mode
        runtime.screen = screen.value
        runtime.updateContext(palette: .light, dark: false, width: 390, height: 700)
        await runtime.start()
        return runtime
    }

    private func send(_ runtime: ThreadMcpAppRuntime, _ message: [String: Any], tapped: Bool) throws {
        try XCTUnwrap(runtime.coordinator).onMessage(JSONSerialization.data(withJSONObject: message), tapped)
    }

    private func requestMode(_ runtime: ThreadMcpAppRuntime, _ mode: String, tapped: Bool) throws {
        try send(runtime, ["jsonrpc": "2.0", "id": 7, "method": "ui/request-display-mode", "params": ["mode": mode]], tapped: tapped)
    }

    func testTheAppHearsWhichModesItMayUse() async throws {
        let screen = Screen()
        let inline = try await runtime(screen)
        XCTAssertEqual(inline.context["availableDisplayModes"] as? [String], ["inline", "fullscreen"])
        XCTAssertEqual(inline.context["displayMode"] as? String, "inline")
        let full = try await runtime(screen, mode: .fullscreen)
        XCTAssertEqual(full.context["displayMode"] as? String, "fullscreen")
        XCTAssertEqual((full.context["containerDimensions"] as? [String: Double])?["height"], 700)
        inline.screen = nil
        inline.updateContext(palette: .light, dark: false, width: 390)
        XCTAssertEqual(inline.context["availableDisplayModes"] as? [String], ["inline"], "no route, no promise")
    }

    func testATapInTheAppOpensItAndTheFeedLetsGo() async throws {
        let screen = Screen()
        let runtime = try await runtime(screen)
        try requestMode(runtime, "fullscreen", tapped: true)
        await waitUntilPolled("full screen") { runtime.isShownFullscreen }
        XCTAssertEqual(screen.opened, 1)
        XCTAssertNil(runtime.coordinator, "one document at a time")
        await runtime.start()
        XCTAssertNil(runtime.coordinator, "the feed does not load a second copy behind the route")
        await runtime.returnFromFullscreen(isActive: true)
        XCTAssertFalse(runtime.isShownFullscreen)
        XCTAssertNotNil(runtime.coordinator)
    }

    /// The close button and an approval only take the route away, so the feed lets that copy finish before it loads its own.
    func testTheFeedWaitsForTheFullScreenCopyToEnd() async throws {
        let screen = Screen()
        let feed = try await runtime(screen)
        let opened = await feed.openFullscreen()
        XCTAssertTrue(opened)
        let full = try await runtime(screen, mode: .fullscreen)
        XCTAssertNotNil(full.coordinator)
        await feed.returnFromFullscreen(isActive: true)
        XCTAssertNil(full.coordinator)
        XCTAssertNotNil(feed.coordinator)
    }

    func testAnAppCannotTakeTheScreenByItself() async throws {
        let screen = Screen()
        let runtime = try await runtime(screen)
        let document = runtime.coordinator
        try requestMode(runtime, "fullscreen", tapped: false)
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(screen.opened, 0)
        XCTAssertTrue(runtime.coordinator === document)
    }

    func testACoveredOrWaitingThreadKeepsTheAppInTheFeed() async throws {
        let screen = Screen()
        let runtime = try await runtime(screen)
        screen.isAvailable = false
        let refused = await runtime.openFullscreen()
        XCTAssertFalse(refused)
        XCTAssertNotNil(runtime.coordinator)
        screen.isAvailable = true
        screen.opens = false
        let failed = await runtime.openFullscreen()
        XCTAssertFalse(failed)
        XCTAssertFalse(runtime.isShownFullscreen)
        XCTAssertNotNil(runtime.coordinator, "its document ended, so it loads again")
    }

    /// The app's own request ends with its document, so the reload may not run inside it.
    func testARequestThatFailsLateStillLoadsTheAppAgain() async throws {
        let screen = Screen()
        screen.opens = false
        let runtime = try await runtime(screen, live: true)
        let first = try XCTUnwrap(runtime.coordinator)
        try requestMode(runtime, "fullscreen", tapped: true)
        await waitUntilPolled("the refused request") { screen.opened == 1 }
        await waitUntilPolled("a new document") { runtime.coordinator != nil && runtime.coordinator !== first }
    }

    func testALinkToTheRouteAlsoLeavesOneDocument() async throws {
        let runtime = try await runtime(Screen())
        runtime.routeOpened()
        XCTAssertNil(runtime.coordinator)
        await runtime.returnFromFullscreen(isActive: true)
        XCTAssertNotNil(runtime.coordinator)
    }

    func testARouteOpenedAgainWhileTheFeedWaitsKeepsTheFeedEmpty() async throws {
        let runtime = try await runtime(Screen())
        runtime.routeOpened()
        await runtime.returnFromFullscreen(isActive: true, isPresented: true)
        XCTAssertTrue(runtime.isShownFullscreen)
        XCTAssertNil(runtime.coordinator)
    }

    func testTheFullScreenAppCanGoBack() async throws {
        let screen = Screen()
        let runtime = try await runtime(screen, mode: .fullscreen)
        try requestMode(runtime, "inline", tapped: false)
        await waitUntilPolled("close") { screen.closed == 1 }
        let second = try await self.runtime(screen, mode: .fullscreen)
        await second.requestedTeardown(generation: second.generation)
        XCTAssertEqual(screen.closed, 2, "an app that asks to go away leaves the route")
    }

    func testTheRouteOpensOverTheThreadAndOnlyClosesItself() async throws {
        let registry = GoatDestinationRegistry()
        registry.register(.threadMcpApp) { _ in EmptyViewForTests() }
        registry.register(.threadBrowserPreview) { _ in EmptyViewForTests() }
        let navigator = GoatNavigator(registry: registry, effects: .none, onUnregisteredRoute: { _ in })
        let model = ThreadDetailViewModel(threadID: "thr-1", client: PreviewGoatCoreClient())
        let route = try XCTUnwrap(ThreadMcpAppScreen.route(environmentID: "env-1", threadID: "thr-1", itemID: "item"))
        XCTAssertNil(ThreadMcpAppScreen.route(environmentID: "", threadID: "thr-1", itemID: "item"))
        let screen = ThreadMcpAppScreen(navigator: navigator, route: route, viewModel: model)
        XCTAssertTrue(screen.isAvailable())
        XCTAssertTrue(screen.open())
        XCTAssertEqual(navigator.presentations.map(\.root), [route])
        XCTAssertFalse(screen.isAvailable())
        navigator.navigate(.threadBrowserPreview(GoatThreadRef(environmentId: "env-1", threadId: "thr-1")))
        screen.close()
        XCTAssertEqual(navigator.presentations.count, 2, "a screen above the app stays")
        navigator.dismissPresentation()
        screen.close()
        XCTAssertTrue(navigator.presentations.isEmpty)
    }
}

private struct EmptyViewForTests: View { var body: some View { Color.clear } }
#endif
