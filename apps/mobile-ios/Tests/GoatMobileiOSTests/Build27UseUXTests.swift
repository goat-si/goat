import XCTest
@testable import GoatMobileiOSCore

/// Build 27: Browser, Computer and Phone Use show what is open now. These tests use only what Build 26 already had, so they also
/// ran, and failed, on its code.
@MainActor
final class Build27UseUXTests: XCTestCase {
    // MARK: Tab list

    private func owner(
        _ broker: LivePreviewRelayBroker, _ tab: String, _ owner: String = "agent", seq: Int, closed: Bool = false, sub: String = "s1"
    ) {
        broker.handleFrame("browser_tab_owner", root: [
            "type": "browser_tab_owner", "subId": sub, "threadId": "thr", "tabId": tab, "owner": owner, "sequence": seq, "closed": closed,
        ], environmentID: "env")
    }

    /// The end of a complete list. `Build28HostWireTests` has the lists that may be short.
    private func caughtUp(_ broker: LivePreviewRelayBroker, sub: String = "s1") {
        broker.handleFrame(
            "browser_tab_owners_caught_up", root: ["subId": sub, "threadId": "thr", "tabsComplete": true], environmentID: "env"
        )
    }

    private func tabs(_ broker: LivePreviewRelayBroker) -> [String] {
        broker.browserTabs(environmentID: "env", rawThreadID: "thr").map(\.id)
    }

    func testAListRefreshDropsUnnamedTabs() {
        let broker = LivePreviewRelayBroker()
        owner(broker, "a", seq: 1)
        owner(broker, "b", seq: 2)
        caughtUp(broker)
        XCTAssertEqual(tabs(broker), ["a", "b"])
        owner(broker, "b", seq: 2, sub: "s2")
        caughtUp(broker, sub: "s2")
        XCTAssertEqual(tabs(broker), ["b"], "the close of a was lost")
        caughtUp(broker, sub: "s3")
        XCTAssertEqual(tabs(broker), [], "a list without names means nothing is open")
    }

    /// A tab that opened after the last end marker and closed while the host dropped frames is in neither message.
    func testALagOrResetStartsTheListOver() {
        let restarts: [(String, [String: Any])] = [
            ("error", ["subId": "s1", "code": "owner_stream_lagged"]), ("thread_reset", ["subId": "s1", "threadId": "thr"]),
        ]
        for (type, root) in restarts {
            let broker = LivePreviewRelayBroker()
            owner(broker, "a", seq: 1)
            caughtUp(broker)
            owner(broker, "lost", seq: 2)
            broker.handleFrame(type, root: root, environmentID: "env")
            owner(broker, "a", seq: 1)
            caughtUp(broker)
            XCTAssertEqual(tabs(broker), ["a"], type)
        }
    }

    func testAnUnknownOwnerIsNeverAPerson() {
        let broker = LivePreviewRelayBroker()
        owner(broker, "a", "unknown", seq: 1)
        owner(broker, "b", "something-new", seq: 2)
        let owners = broker.browserTabs(environmentID: "env", rawThreadID: "thr").map(\.owner)
        XCTAssertEqual(owners.count, 2)
        XCTAssertFalse(owners.contains(.person))
    }

    func testAReconnectKeepsTheLastListUntilTheNextOne() {
        let broker = LivePreviewRelayBroker()
        owner(broker, "a", seq: 9)
        owner(broker, "b", seq: 10)
        caughtUp(broker)
        broker.handleDisconnected(environmentID: "env")
        XCTAssertEqual(tabs(broker), ["a", "b"])
        owner(broker, "b", "person", seq: 1, sub: "s2")
        caughtUp(broker, sub: "s2")
        XCTAssertEqual(tabs(broker), ["b"])
        XCTAssertEqual(broker.browserTabs(environmentID: "env", rawThreadID: "thr").first?.owner, .person, "the host counts from the start")
    }

    // MARK: Float card

    func testNoTabsDrawsNoCardEvenAfterBrowserWork() {
        var model = RemoteBrowserThreadFloatModel()
        var input = RemoteBrowserThreadFloatInput(threadKey: "one")
        input.tabs = [.init(id: "a", owner: .agent)]
        model.update(input)
        XCTAssertEqual(model.cards.count, 1)
        input.tabs = []
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
    }

    // MARK: Live view

    /// A headless browser streams a picture and has no tab in the list.
    func testALivePictureWinsOverAnEmptyTabList() async {
        let model = RemoteBrowserViewModel(service: Build27HeadlessBrowser(), threadId: "thread")
        await model.load()
        await waitUntilPolled("the picture") { model.frame != nil }
        XCTAssertTrue(model.tabs.isEmpty)
        XCTAssertFalse(model.showsOpenPage)
        XCTAssertNil(model.unavailableReason)
        model.teardown()
    }

    func testAFinishedRunIsNotAnEmergencyStop() async {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", surface: .desktop)
        await model.load()
        await waitUntilPolled("the picture") { model.frame != nil }
        await service.pushUnavailable(tabId: "tab-agent-1", reason: "stopped")
        await waitUntilPolled("the end of the run") { model.frame == nil }
        XCTAssertFalse(model.isStopped)
        XCTAssertFalse(model.showsResume, "nothing was stopped, so there is nothing to resume")
        XCTAssertNotEqual(model.unavailableReason, .stopped)
        model.teardown()
    }

    func testTheTabsMenuIsThereFromOneTab() async {
        let model = RemoteBrowserViewModel(service: PreviewRemoteBrowserService(tabs: [.init(id: "a", owner: .agent)]), threadId: "thread")
        await model.load()
        XCTAssertTrue(model.showsTabMenu)
        model.teardown()
    }

    // MARK: Devices

    func testAnUnpluggedDeviceClosesTheOpenScreen() async throws {
        let client = PreviewDevicePreviewClient()
        let timer = ManualTimer()
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: client, sleeper: { _ in try await timer.park() }
        )
        await model.load()
        let key = try XCTUnwrap(model.selectedPreview?.key)
        await DevicePreviewFixtures.waitForStream(client, key: key)
        var gone = DeviceServiceSnapshot.preview
        gone.sessions = []
        await client.setSnapshot(gone)
        await client.emit(.status(.error("gone")), deviceKey: key)
        await waitUntilPolled("the screen closes") { model.shouldClose }
        model.stop()
    }
}

/// Streams a page and lists no tab, like a computer without the desktop app or a thread behind another computer.
actor Build27HeadlessBrowser: RemoteBrowserServiceProtocol {
    nonisolated func sessionStates() -> AsyncStream<RemoteBrowserSessionState> { AsyncStream { $0.yield(.connected(generation: 1)) } }
    func capabilities() async throws -> RemoteBrowserCapabilities { .all }
    func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess { .watchAndControl }
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab] { [] }
    nonisolated func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> { AsyncStream { $0.yield([]) } }
    nonisolated func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        AsyncStream { $0.yield(.frame(RemoteBrowserFrame(tabId: nil, seq: 1, width: 2, height: 2, data: Data([1])))) }
    }
    nonisolated func controlUpdates(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?> {
        AsyncStream { $0.finish() }
    }
    func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? { nil }
    func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? { nil }
    func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64 { 1 }
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState? { nil }
    func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {}
}
