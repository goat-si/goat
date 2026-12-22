import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22: regressions for the Build 21 heat report (idle Threads list at 62% CPU on a 21-host fleet)
/// and the Bot Home work list that showed every failed run.
final class Build22ThermalAndBotHomeCapTests: XCTestCase {
    @MainActor
    private final class Probe {
        var builds = 0
        var allowed = false
    }

    private func thread(
        _ id: String,
        env: String = "env-mac",
        status: ThreadListStatus = .ready,
        title: String? = nil,
        updatedAt: Date? = nil,
        preview: String = ""
    ) -> ThreadSummary {
        ThreadSummary(
            id: "\(env)::\(id)", title: title ?? id, projectName: "goat", machineName: "Mac",
            previewText: preview, runState: status.runState, unreadCount: 0, isPinned: false,
            isArchived: false, isOwnedAgent: false, machineID: env, status: status,
            projectID: "proj-1", updatedAt: updatedAt
        )
    }

    private func item(_ id: String, _ status: ThreadListStatus) -> GoatBotHomeWorkItem {
        GoatBotHomeWorkItem(thread: thread(id, status: status))
    }

    // MARK: - Bot Home work fold

    /// RN `groupBotWork` puts failed and cancelled tasks in `done` (botWork.ts), so they fold behind Show more.
    /// Filing them under `waiting` showed all 48 failed threads of one Mac.
    func testFailedAndLimitedWorkFoldsWithFinishedInsteadOfFloodingWaiting() {
        let failed = (0..<48).map { item("failed-\($0)", $0.isMultiple(of: 2) ? .failed : .limited) }
        let partition = GoatBotHomeWorkPartition(items: [item("run", .working), item("ask", .input)] + failed)
        XCTAssertEqual(partition.running.map(\.thread.title), ["run"])
        XCTAssertEqual(partition.waiting.map(\.thread.title), ["ask"])
        XCTAssertEqual(partition.finished.count, 48)
        XCTAssertEqual(partition.visibleFinished(showAllFinished: false).count, 2)
    }

    func testRowsThatNeedAPersonStayInWaiting() {
        let partition = GoatBotHomeWorkPartition(items: [item("a", .approval), item("i", .input), item("r", .request)])
        XCTAssertEqual(partition.waiting.count, 3)
        XCTAssertTrue(partition.finished.isEmpty)
    }

    // MARK: - Destination registry

    /// Asking whether a route can be drawn must not build its screen: thread headers ask on every redraw, and
    /// building the GOAT Bot screen sorts the whole fleet on the main thread.
    @MainActor
    func testCanDrawNeverBuildsAFullyRegisteredScreen() {
        let registry = GoatDestinationRegistry()
        let probe = Probe()
        registry.register(.goatBot) { _ -> Text in
            probe.builds += 1
            return Text("bot")
        }
        for _ in 0..<20 { XCTAssertTrue(registry.canDraw(.goatBot())) }
        XCTAssertEqual(probe.builds, 0)
        XCTAssertNotNil(registry.view(for: .goatBot()))
        XCTAssertEqual(probe.builds, 1)
        registry.unregister(.goatBot)
        XCTAssertFalse(registry.canDraw(.goatBot()))
    }

    /// A partial registration decides per route, so it is still asked.
    @MainActor
    func testCanDrawStillAsksAPartialRegistration() {
        let registry = GoatDestinationRegistry()
        let probe = Probe()
        registry.registerPartial(.goatBot) { _ in probe.allowed ? AnyView(Text("bot")) : nil }
        XCTAssertFalse(registry.canDraw(.goatBot()))
        probe.allowed = true
        XCTAssertTrue(registry.canDraw(.goatBot()))
        registry.register(.goatBot) { _ in Text("bot") }
        registry.registerPartial(.goatBot) { _ in nil }
        XCTAssertFalse(registry.canDraw(.goatBot()), "The latest registration decides")
    }

    // MARK: - Threads list projection

    /// A live card update used to cancel the projection in flight and throw its result away, so a busy fleet kept
    /// a core working on lists nobody saw.
    @MainActor
    func testLiveUpdateNeverDiscardsTheProjectionInFlight() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b22.\(UUID().uuidString)")!)
        )
        let first = (0..<400).map { thread("t\($0)", updatedAt: Date(timeIntervalSince1970: Double($0))) }
        await vm.loadPage { _ in
            ThreadPageResult(items: Array(first.prefix(50)), nextCursor: nil, hasMore: true, totalCount: first.count)
        }
        func render(_ threads: [ThreadSummary]) {
            _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
        }
        render(first)
        // Let the first pass leave for the projector queue. It can only commit on this actor, after the next await.
        await Task.yield()
        var latest = first
        for tick in 0..<10 {
            latest[3] = thread("t3", status: .working, title: "tick \(tick)", updatedAt: Date())
            render(latest)
        }
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionCount, 2, "The pass in flight is shown, then one pass covers all ten updates")
        XCTAssertEqual(vm.projectedRenderSnapshot?.threads.first { $0.id == latest[3].id }?.title, "tick 9")
    }
}
