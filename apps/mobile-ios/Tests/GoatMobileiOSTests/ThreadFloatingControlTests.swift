import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The floating working control over the composer (RN `floating-working-control.tsx:214-291`,
/// `ThreadDetailScreen.tsx:812-813,1632-1665`).
@MainActor
final class ThreadFloatingControlTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-1", threadId: "t1")
    private let agents = AgentPillSegment(label: "2/3", accessibilityLabel: "2 of 3 agents working")

    private func everythingOpenable() -> ThreadFloatingControlInput {
        var input = ThreadFloatingControlInput()
        input.isReady = true
        input.canOpenDevicePreview = true
        input.canOpenBrowserPreview = true
        input.canOpenAgents = true
        input.canOpenQueue = true
        return input
    }

    func testEachSegmentShowsOnlyAboveZeroInRNOrder() {
        var input = everythingOpenable()
        XCTAssertEqual(ThreadFloatingControlLogic.state(input).visibleSegments, [])
        input.devicePreviewCount = 2
        input.browserTabCount = 3
        input.agents = agents
        input.queuedCount = 1
        XCTAssertEqual(ThreadFloatingControlLogic.state(input).visibleSegments, [
            .devicePreview(2), .browserPreview(3), .agents(agents), .queued(1),
        ])
    }

    func testASegmentWhoseScreenCannotOpenIsHidden() {
        var input = ThreadFloatingControlInput()
        input.isReady = true
        input.devicePreviewCount = 2
        input.browserTabCount = 3
        input.agents = agents
        input.queuedCount = 1
        XCTAssertEqual(ThreadFloatingControlLogic.state(input).visibleSegments, [], "no dead buttons")
        input.canOpenAgents = true
        XCTAssertEqual(ThreadFloatingControlLogic.state(input).visibleSegments, [.agents(agents)])
    }

    func testNoStopWithoutAStopOrBackgroundStatus() {
        var input = everythingOpenable()
        input.agents = agents
        XCTAssertNil(ThreadFloatingControlLogic.state(input).stop)
    }

    func testScrollToEndOnlyForAReadyThreadThatStoppedFollowingTheEnd() {
        var input = everythingOpenable()
        input.followsEnd = true
        XCTAssertFalse(ThreadFloatingControlLogic.state(input).showsScrollToEnd)
        input.followsEnd = false
        XCTAssertTrue(ThreadFloatingControlLogic.state(input).showsScrollToEnd)
        input.isReady = false
        XCTAssertFalse(ThreadFloatingControlLogic.state(input).showsScrollToEnd, "not before the feed is ready")
        input.isReady = true
        input.isDraft = true
        XCTAssertFalse(ThreadFloatingControlLogic.state(input).showsScrollToEnd, "never on a draft")
    }

    func testADraftShowsNoBrowserTabs() {
        var input = everythingOpenable()
        input.isDraft = true
        input.browserTabCount = 2
        input.devicePreviewCount = 1
        XCTAssertEqual(ThreadFloatingControlLogic.state(input).visibleSegments, [.devicePreview(1)])
    }

    func testOnlyAgentTabsAndThisThreadsDeviceSessionsCount() {
        let tabs = [
            RemoteBrowserTab(id: "a", owner: .agent), RemoteBrowserTab(id: "b", owner: .person),
            RemoteBrowserTab(id: "c", owner: .agent),
        ]
        XCTAssertEqual(ThreadFloatingControlLogic.browserTabCount(tabs), 2)
        let snapshot = DeviceServiceSnapshot(hosts: [], devices: [], sessions: [
            DeviceSessionRecord(threadId: "t1", hostId: "h", deviceId: "d1", platform: .ios, openedAt: "0"),
            DeviceSessionRecord(threadId: "t2", hostId: "h", deviceId: "d2", platform: .ios, openedAt: "0"),
        ])
        XCTAssertEqual(ThreadFloatingControlLogic.devicePreviewCount(snapshot, threadId: "t1"), 1)
        XCTAssertEqual(ThreadFloatingControlLogic.devicePreviewCount(nil, threadId: "t1"), 0, "an unread state counts none")
    }

    func testRoutedSegmentsExistOnlyForRegisteredRoutes() {
        let registry = GoatDestinationRegistry()
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        var floating = ThreadChromeDestinations.routed(through: nav, thread: ref).floating
        XCTAssertNil(floating.openAgents)
        XCTAssertNil(floating.openQueue)
        XCTAssertNil(floating.openDevicePreview)
        XCTAssertNil(floating.openBrowserPreview)

        registry.register(.threadAgents) { _ in Text("Agents") }
        floating = ThreadChromeDestinations.routed(through: nav, thread: ref).floating
        XCTAssertNil(floating.openQueue, "Queue waits for the composer lane's ThreadQueue screen")
        let openAgents = try? XCTUnwrap(floating.openAgents)
        openAgents?()
        XCTAssertEqual(nav.presentations.last?.root, .threadAgents(ref))
    }

    func testPreviewRosterGivesTheAgentsPill() async throws {
        let model = ThreadFloatingControlModel()
        let task = Task { await model.run(environmentID: "mac-studio", threadID: "thr-keychain",
                                          client: PreviewGoatCoreClient(), live: LiveSurfaceClients()) }
        defer { task.cancel() }
        let deadline = Date().addingTimeInterval(5)
        // discipline-allow: test-fixed-sleep polls for the roster with a deadline; it never reads a result after a fixed wait
        while model.agents == nil, Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(model.agents?.label, "3/5")
    }

    func testAnUnboundClientShowsNoAgentsPill() async {
        let model = ThreadFloatingControlModel()
        await model.run(environmentID: "e", threadID: "t", client: UnconfiguredGoatCoreClient(), live: LiveSurfaceClients())
        XCTAssertNil(model.agents)
        XCTAssertEqual(model.devicePreviewCount, 0)
        XCTAssertEqual(model.browserTabCount, 0)
    }
}
