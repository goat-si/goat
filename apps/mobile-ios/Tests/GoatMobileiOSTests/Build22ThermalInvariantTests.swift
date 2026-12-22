import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22: the cheaper paths answer exactly like the ones they replaced, and live work stays paced.
final class Build22ThermalInvariantTests: XCTestCase {
    private func thread(
        _ id: String,
        env: String = "env-mac",
        status: ThreadListStatus = .ready,
        updatedAt: Date? = nil,
        botSession: Bool? = nil,
        parent: String? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: "goat", machineName: "Mac", previewText: "", runState: status.runState,
            unreadCount: 0, isPinned: false, isArchived: false, isOwnedAgent: false, machineID: env, status: status,
            projectID: "proj-1", updatedAt: updatedAt, botSession: botSession, parentThreadID: parent
        )
    }

    private func item(_ id: String, _ status: ThreadListStatus) -> GoatBotHomeWorkItem {
        GoatBotHomeWorkItem(thread: thread(id, status: status))
    }

    // MARK: - Bot Home cap

    func testCollapsedHomeShowsAtMostSixActiveAndTwoFinishedRows() {
        let running = (0..<14).map { item("run-\($0)", .working) }
        let waiting = (0..<5).map { item("ask-\($0)", .input) }
        let finished = (0..<3_000).map { item("fin-\($0)", $0 < 40 ? .failed : .ready) }
        let partition = GoatBotHomeWorkPartition(items: running + waiting + finished)
        let collapsed = partition.visibleRows(expanded: false)
        XCTAssertEqual(
            collapsed.items.map(\.id),
            ["run-0", "run-1", "run-2", "ask-0", "ask-1", "ask-2", "fin-0", "fin-1"],
            "A long running list keeps room for rows that wait on the person"
        )
        XCTAssertEqual(collapsed.hiddenCount, 14 + 5 + 3_000 - 8)
        XCTAssertTrue(partition.isWorkRowCollapsed("run-3", showAllFinished: false))
        XCTAssertFalse(partition.isWorkRowCollapsed("ask-2", showAllFinished: false))
        XCTAssertFalse(partition.isWorkRowCollapsed("unknown", showAllFinished: false))
    }

    func testExpandedHomeRevealsInSteps() {
        let partition = GoatBotHomeWorkPartition(items: (0..<3_000).map { item("fin-\($0)", .ready) })
        XCTAssertEqual(partition.visibleRows(expanded: true).items.count, 20)
        XCTAssertEqual(partition.visibleRows(expanded: true, revealLimit: 40).items.count, 40)
        XCTAssertEqual(partition.visibleRows(expanded: true, revealLimit: 4_000).hiddenCount, 0)
    }

    func testShortHomeListHasNothingToFold() {
        let partition = GoatBotHomeWorkPartition(items: [item("run", .working), item("ask", .input), item("fin", .ready)])
        XCTAssertEqual(partition.visibleRows(expanded: false).items.map(\.id), ["run", "ask", "fin"])
        XCTAssertEqual(partition.visibleRows(expanded: false).hiddenCount, 0)
    }

    func testShowMoreNamesTheHiddenCountInBothLanguages() {
        XCTAssertEqual(GoatBotHomeL10n.showMore(count: 7, locale: Locale(identifier: "ko")), "더 보기 (7)")
        XCTAssertEqual(GoatBotHomeL10n.showMore(count: 7, locale: Locale(identifier: "en")), "Show more (7)")
    }

    // MARK: - Host-scoped ids

    func testByteScanAgreesWithTheTrimmingParse() {
        let parts = ["", " ", "a", "env-1", "::", ":", "goat-bot-session:x", "한글", "\u{00A0}", "\n", "\t", "e\u{301}", "a b"]
        for one in parts { for two in parts { for three in parts { for four in parts {
            let value = one + two + three + four
            let expected = HostScopedThreadID.parseTrimming(value)
            XCTAssertEqual(HostScopedThreadID.parse(value), expected, "parse \(value.debugDescription)")
            XCTAssertEqual(
                HostScopedThreadID.rawThreadID(from: value),
                expected?.threadID ?? value.trimmingCharacters(in: .whitespacesAndNewlines),
                "rawThreadID \(value.debugDescription)"
            )
        } } } }
        XCTAssertEqual(HostScopedThreadID.format(environmentID: "env", threadID: "env::t"), "env::t")
        XCTAssertEqual(HostScopedThreadID.format(environmentID: "other", threadID: "env::t"), "other::t")
        XCTAssertEqual(HostScopedThreadID.format(environmentID: "env", threadID: "t"), "env::t")
        XCTAssertEqual(HostScopedThreadID.format(environmentID: " env ", threadID: " t "), "env::t")
    }

    func testBridgedStringsParseLikeNativeOnes() {
        let bridged = NSMutableString(string: "env-1::thread-한글-1") as String
        XCTAssertEqual(HostScopedThreadID.parse(bridged)?.environmentID, "env-1")
        XCTAssertEqual(HostScopedThreadID.rawThreadID(from: bridged), "thread-한글-1")
    }

    // MARK: - Bot visibility

    /// Parents may be named by the scoped id, the raw id, or a raw id two machines share.
    func testHiddenBotThreadsResolveEveryParentSpelling() {
        let threads = [
            thread("a::goat-bot-session:1", env: "a"),
            thread("a::child-scoped", env: "a", parent: "a::goat-bot-session:1"),
            thread("a::child-raw", env: "a", parent: "goat-bot-session:1"),
            thread("a::grandchild", env: "a", parent: "child-raw"),
            thread("a::session", env: "a", botSession: true),
            thread("b::session", env: "b"),
            thread("b::own", env: "b", parent: "session"),
            thread("c::ambiguous", env: "c", parent: "session"),
            thread("c::elsewhere", env: "c", parent: "child-raw"),
            thread("b::plain", env: "b"),
        ]
        XCTAssertEqual(ThreadGoatBotVisibility.hiddenBotThreadIDs(in: threads), [
            "a::goat-bot-session:1", "a::child-scoped", "a::child-raw", "a::grandchild", "a::session", "c::elsewhere",
        ])
        XCTAssertEqual(
            ThreadGoatBotVisibility.hiddenBotThreadIDs(in: threads, knownBotSessionThreadIDs: ["b::session"])
                .subtracting(ThreadGoatBotVisibility.hiddenBotThreadIDs(in: threads)),
            ["b::session", "b::own"]
        )
        XCTAssertEqual(
            ThreadGoatBotVisibility.hiddenBotThreadIDs(
                in: threads, hidesObservationThreads: false, foldedBotThreadIDs: ["a::child-raw"]
            ),
            ["a::child-raw", "a::grandchild", "c::elsewhere"]
        )
    }

    // MARK: - Pacing

    @MainActor
    func testCoalescerRestsBetweenPassesAndKeepsTheLastEvent() async {
        let coalescer = LiveRefreshCoalescer(minIntervalMs: 200)
        var ran: [Int] = []
        var startedAt: [ContinuousClock.Instant] = []
        func send(_ event: Int) {
            coalescer.schedule(debounceMs: 0) {
                ran.append(event)
                startedAt.append(.now)
            }
        }
        let begin = ContinuousClock.now
        send(0)
        await coalescer.waitForIdle()
        for event in 1...5 { send(event) }
        await coalescer.waitForIdle()
        XCTAssertEqual(ran, [0, 5], "Events during the rest share one pass that runs the newest")
        XCTAssertGreaterThanOrEqual(startedAt[1] - startedAt[0], .milliseconds(200))
        XCTAssertLessThan(startedAt[0] - begin, .milliseconds(200), "The first event after a quiet spell is not held back")
    }

    @MainActor
    func testCoalescerSpacesAnEventThatArrivesDuringAPass() async {
        let coalescer = LiveRefreshCoalescer(minIntervalMs: 150)
        var startedAt: [ContinuousClock.Instant] = []
        coalescer.schedule(debounceMs: 0) {
            startedAt.append(.now)
            coalescer.schedule(debounceMs: 0) { startedAt.append(.now) }
        }
        await coalescer.waitForIdle()
        XCTAssertEqual(startedAt.count, 2)
        XCTAssertGreaterThanOrEqual(startedAt[1] - startedAt[0], .milliseconds(150))
    }

    @MainActor
    func testProjectionIntervalGrowsWithTheCostOfAPassWithinBounds() {
        XCTAssertEqual(ThreadsProjectionPacer.interval(afterPassOf: .milliseconds(10)), .seconds(1))
        XCTAssertEqual(ThreadsProjectionPacer.interval(afterPassOf: .milliseconds(250)), .seconds(2))
        XCTAssertEqual(ThreadsProjectionPacer.interval(afterPassOf: .seconds(5)), .seconds(3))
    }

    /// Live changes wait for the interval; something the person touched does not.
    @MainActor
    func testAFilterProjectsAtOnceWhileALiveChangeWaits() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b22i.\(UUID().uuidString)")!)
        )
        var threads = (0..<400).map { thread("env-mac::t\($0)", updatedAt: Date(timeIntervalSince1970: Double($0))) }
        func render() {
            _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
        }
        render()
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionCount, 1)

        vm.projectionPacer.forgetInteractionForTesting()
        threads[0] = thread("env-mac::t0", status: .working, updatedAt: Date())
        render()
        XCTAssertNotNil(vm.projectionPacer.queued, "A live change is queued")
        XCTAssertGreaterThan(vm.projectionPacer.remainingRest(), .zero, "and waits for the next interval")

        vm.openSearch(entryOffset: nil)
        vm.searchQuery = "t1"
        let touchedAt = ContinuousClock.now
        render()
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionCount, 2)
        XCTAssertLessThan(ContinuousClock.now - touchedAt, .milliseconds(600), "A search never waits for the interval")
    }

    /// A row the person settled, pinned or renamed must not wait for the live interval.
    @MainActor
    func testWhatARowActionBringsBackSkipsTheInterval() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b22a.\(UUID().uuidString)")!)
        )
        var threads = (0..<400).map { thread("env-mac::t\($0)", updatedAt: Date(timeIntervalSince1970: Double($0))) }
        func render() {
            _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
        }
        render()
        await vm.waitForBackgroundProjectionIdle()
        // Only live data from here on, with no recent touch.
        vm.projectionPacer.forgetInteractionForTesting()
        threads[0] = thread("env-mac::t0", status: .working, updatedAt: Date())
        render()
        XCTAssertGreaterThan(vm.projectionPacer.remainingRest(), .zero)

        let page = Array(threads.prefix(50))
        let actedAt = ContinuousClock.now
        await vm.loadPage { _ in ThreadPageResult(items: page, nextCursor: nil, hasMore: false, totalCount: 50) }
        render()
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionCount, 2)
        XCTAssertLessThan(ContinuousClock.now - actedAt, .milliseconds(600))
    }

    /// Retry on a failed launch group shows its spinner at once; a group that fails on its own is live data.
    @MainActor
    func testRetryingALaunchGroupProjectsAtOnce() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b22r.\(UUID().uuidString)")!)
        )
        let threads = (0..<400).map { thread("env-mac::t\($0)", updatedAt: Date(timeIntervalSince1970: Double($0))) }
        func render() {
            _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
        }
        render()
        await vm.waitForBackgroundProjectionIdle()
        vm.projectionPacer.forgetInteractionForTesting()
        vm.failedLaunchGroupParentIDs = ["env-mac::t1"]
        render()
        XCTAssertFalse(vm.projectionPacer.followsRecentInteraction, "A failure is not a touch")

        vm.failedLaunchGroupParentIDs = []
        vm.loadingLaunchGroupParentIDs = ["env-mac::t1"]
        let tappedAt = ContinuousClock.now
        render()
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertTrue(vm.projectionPacer.followsRecentInteraction)
        XCTAssertLessThan(ContinuousClock.now - tappedAt, .milliseconds(600))
    }

    /// Two live changes before the page check runs: the first needs the host page again, the second alone would not.
    @MainActor
    func testAReplacedPageCheckStillReloadsForTheEarlierChange() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b22p.\(UUID().uuidString)")!)
        )
        var threads = (0..<400).map { thread("env-mac::t\($0)", status: .working, updatedAt: Date(timeIntervalSince1970: 1)) }
        vm.noteWorkspaceThreads(threads)
        await vm.waitForBackgroundProjectionIdle()
        vm.projectionPacer.forgetPageReloadForTesting()
        let before = vm.hostRevision
        threads[0] = thread("env-mac::t0", status: .ready, updatedAt: Date(timeIntervalSince1970: 2))
        vm.noteWorkspaceThreads(threads)
        threads[1] = thread("env-mac::t1", status: .working, updatedAt: Date(timeIntervalSince1970: 3))
        vm.noteWorkspaceThreads(threads)
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.hostRevision, before + 1)
    }

    /// Leaving the list while a change waits must not lose it.
    @MainActor
    func testHidingTheListWhileAChangeWaitsShowsItOnReturn() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b22h.\(UUID().uuidString)")!)
        )
        vm.backReturnSettleDelayNanoseconds = 0
        var threads = (0..<400).map { thread("env-mac::t\($0)", updatedAt: Date(timeIntervalSince1970: Double($0))) }
        let page = Array(threads.prefix(50))
        await vm.loadPage { _ in ThreadPageResult(items: page, nextCursor: nil, hasMore: false, totalCount: 50) }
        func render() {
            _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
        }
        render()
        await vm.waitForBackgroundProjectionIdle()
        vm.projectionPacer.forgetInteractionForTesting()
        threads[0] = thread("env-mac::t0", status: .working, updatedAt: Date())
        render()
        vm.setTabActive(false)
        XCTAssertNil(vm.backgroundProjectionTask)
        XCTAssertNil(vm.projectionPacer.queued)
        vm.setTabActive(true)
        render()
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.projectedRenderSnapshot?.threads.first { $0.id == "env-mac::t0" }?.status, .working)
    }

    // MARK: - GOAT Bot route

    /// SwiftUI re-creates the screen value whenever its parent redraws; only a drawn screen may read the fleet.
    @MainActor
    func testCreatingTheBotScreenValueBuildsNoModel() {
        var built = 0
        let models = GoatBotRouteModels { _ in
            built += 1
            return GoatBotFullViewModel(service: PreviewGoatBotFullService(workspaceClient: PreviewGoatCoreClient()))
        }
        XCTAssertEqual(built, 0)
        let first = models.viewModel
        XCTAssertTrue(models.viewModel === first)
        XCTAssertEqual(built, 1)
    }

    /// Nothing but Home reads the work list, so it is built only while Home is open. It holds the threads this bot
    /// started. The running strip in the chat stays live either way.
    @MainActor
    func testHomeWorkIsBuiltOnlyWhileHomeIsOpen() {
        let models = GoatBotRouteModels { _ in
            let model = GoatBotFullViewModel(service: PreviewGoatBotFullService(workspaceClient: PreviewGoatCoreClient()))
            model.chatID = "chat"
            return model
        }
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G", activeMachine: nil, machines: [], bots: [],
            threads: [
                thread("env-mac::old", status: .working, updatedAt: Date(timeIntervalSince1970: 1), parent: "chat"),
                thread("env-mac::new", status: .working, updatedAt: Date(timeIntervalSince1970: 2), parent: "chat"),
                thread("env-mac::other"),
            ],
            inboxItems: [], librarySections: []
        )
        models.sync(from: snapshot)
        XCTAssertEqual(models.viewModel.activeWork.map(\.title), ["env-mac::new", "env-mac::old"])
        XCTAssertTrue(models.viewModel.homeWorkItems.isEmpty)

        models.state.isHomePresented = true
        models.sync(from: snapshot)
        XCTAssertEqual(models.viewModel.homeWorkItems.count, 2)
        XCTAssertEqual(models.viewModel.activeWork.map(\.title), ["env-mac::new", "env-mac::old"])
    }
}
