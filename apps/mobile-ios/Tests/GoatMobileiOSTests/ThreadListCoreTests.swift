// discipline-allow: test-no-duplicate-sibling-file the suggested file tests adding a machine, no file tests the list bridge
// discipline-allow: test-bloat-ratio covers the new bridge ThreadListPartition+Core.swift, which has another file stem
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// How the phone's threads reach the shared rules and come back. The rules have their own tests in crates/goat2-client-core.
@MainActor
final class ThreadListCoreTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func thread(
        _ id: String, machine: String = "m", status: ThreadListStatus = .ready, unread: Int = 0, pinned: Bool = false, project: String = "", kind: String? = nil,
        by launcher: ThreadLaunchOrigin? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: project, machineName: machine, previewText: "", runState: status.runState, unreadCount: unread, isPinned: pinned,
            machineID: machine, status: status, projectID: project, botWorkKind: kind, launchOrigin: launcher
        )
    }

    private func input(_ threads: [ThreadSummary], _ edit: (inout ThreadListPartitionInput) -> Void = { _ in }) -> ThreadListPartitionInput {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle.capabilities = ["m": [.settlement, .snooze]]
        input.now = F.now
        edit(&input)
        return input
    }

    // MARK: - A failure of the core

    private final class Core: @unchecked Sendable { var fails = false }

    private func builder(_ core: Core) -> ThreadListLayoutBuilder {
        ThreadListLayoutBuilder { input in
            guard core.fails else { return ThreadListPartition.build(input) }
            var layout = ThreadListLayout(items: [], hasAnyThreads: !input.threads.isEmpty)
            layout.hasFailed = true
            return layout
        }
    }

    func testAFailureKeepsTheLastGoodListOfTheSameView() {
        let core = Core(), builder = builder(core), logged = LockedLines()
        GoatCoreLog.setTestSink { level, line in logged.add("\(level) \(line)") }
        defer { GoatCoreLog.setTestSink(nil) }
        let good = builder.build(input([thread("one", unread: 1)]))
        core.fails = true
        let kept = builder.build(input([thread("one", unread: 1), thread("two", unread: 1)]))
        XCTAssertTrue(kept.hasFailed)
        XCTAssertEqual(kept.items, good.items)
        XCTAssertEqual(logged.lines.filter { $0.contains("thread list") }.count, 1)

        let other = builder.build(input([thread("one", unread: 1)]) { $0.machineID = "m" })
        XCTAssertEqual(other.items, [], "the list of another choice is no answer")
        XCTAssertTrue(other.hasAnyThreads, "a failure is no empty account")
        XCTAssertNil(other.settledByPriorityID, "so the holds stay")
    }

    func testAFailureIsNotKeptAndTheLastLineOffersARetry() {
        let core = Core(), viewModel = F.viewModel()
        viewModel.layoutBuilder = builder(core)
        core.fails = true
        let threads = [thread("one", unread: 1)]
        let failed = viewModel.layout(threads: threads, selectedThreadID: nil)
        XCTAssertEqual(viewModel.paging(layout: failed)?.failed, true)
        core.fails = false
        XCTAssertEqual(viewModel.layout(threads: threads, selectedThreadID: nil).priorityThreadIDs, ["one"])
    }

    // MARK: - Reads

    private func reading(_ calls: Set<ThreadListCall>) -> ThreadListLayout {
        ThreadListPartition.build(input([thread("m::held"), thread("m::news", unread: 1), thread("m::runs", status: .working)]) {
            $0.lifecycle.calls = calls
            $0.priorityHolds = ["m::held": false, "m::news": false, "m::runs": false]
        })
    }

    /// The core names rows by machine and id. The plans have the phone's ids.
    func testThePlansNameThreadsAsThePhoneDoes() {
        let layout = reading([.markRead])
        XCTAssertEqual(layout.markAllReadPlan.markReadIDs, ["m::news"])
        XCTAssertEqual(layout.markAllReadPlan.releaseIDs, ["m::news"])
        XCTAssertEqual(layout.markAllReadPlan.rowIDs["m::news"], "m::news")
        XCTAssertEqual(layout.clearReadPlan.releaseIDs, ["m::held", "m::news"])
    }

    func testWithoutTheReadCallClearOnlyLetsGoOfRowsThatNothingButTheHoldKeeps() {
        let layout = reading([])
        XCTAssertTrue(layout.markAllReadPlan.isEmpty)
        XCTAssertEqual(layout.clearReadPlan.releaseIDs, ["m::held"])
        XCTAssertEqual(layout.clearReadPlan.markReadIDs, [])
    }

    func testAListWithoutPriorityLeavesTheHoldsAlone() {
        XCTAssertNil(ThreadListPartition.build(input([thread("one")]) { $0.searchQuery = "one" }).settledByPriorityID)
        XCTAssertEqual(ThreadListPartition.build(input([thread("one", unread: 1)])).settledByPriorityID, ["one": false])
    }

    // MARK: - Bots

    /// A held thread that came back as running would start its hold again and never leave.
    func testAHeldBotThreadIsNotNamedAsRunning() {
        let ended = thread("bot", kind: "coding"), runs = thread("other", status: .working, kind: "coding")
        for hides in [true, false] {
            let layout = ThreadListPartition.build(input([ended, runs]) {
                $0.heldBotThreadIDs = ["bot", "other"]
                $0.hidesGoatBotThreads = hides
            })
            XCTAssertEqual(layout.runningBotThreads.map(\.id), ["other"])
            XCTAssertEqual(layout.rows, [], "it stands in the fold until it is let go")
        }
        XCTAssertEqual(ThreadListPartition.build(input([ended])).rows.map(\.id), [], "the shelf is closed")
        XCTAssertEqual(ThreadListPartition.build(input([ended])).settledCount, 1, "and then it has its row again")
    }

    func testTheHoldEndsWhileTheListStillDrawsTheThread() {
        var clock = F.now
        let viewModel = F.viewModel(now: { clock }), ended = thread("bot", kind: "coding")
        viewModel.noteRunningBotThreads(["bot"])
        for _ in 0..<3 {
            viewModel.noteRunningBotThreads(viewModel.layout(threads: [ended], selectedThreadID: nil).runningBotThreads.map(\.id))
            clock += 1
        }
        viewModel.expireBotsFoldHold()
        XCTAssertTrue(viewModel.botsFoldHold.isEmpty)
    }

    func testAPinnedBotThreadStaysInPinnedWhileBotThreadsAreShown() {
        let pinned = thread("bot", status: .working, pinned: true, kind: "coding")
        let shown = ThreadListPartition.build(input([pinned]))
        XCTAssertEqual(shown.items.map(\.id), ["pinned-header", "row:bot"])
        XCTAssertEqual(shown.runningBotThreads, [])
        XCTAssertEqual(ThreadListPartition.build(input([pinned]) { $0.hidesGoatBotThreads = true }).runningBotThreads.map(\.id), ["bot"])
    }

    /// The bot started a worker, and the worker started the thread. Only every thread that the phone holds shows that.
    func testTheFoldFindsTheBotBehindAWorker() {
        func bot(_ id: String, session: String) -> BotRosterItem {
            BotRosterItem(id: id, name: id.uppercased(), roleSummary: "", machineID: "m", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: session)
        }
        let bots = [bot("goat", session: "main"), bot("owl", session: "nest")]
        let work = thread("m::work", status: .working, kind: "coding", by: ThreadLaunchOrigin(kind: "launch", threadID: "worker"))
        let worker = thread("m::worker", by: ThreadLaunchOrigin(kind: "launch", threadID: "nest"))
        let found = ThreadListPartition.dispatchingBots(for: [work], among: [thread("m::plain"), worker, work], bots: bots)
        XCTAssertEqual(found["m::work"], ThreadListDispatchingBot(bot: bots[1], name: "OWL"))
        XCTAssertEqual(ThreadListPartition.dispatchingBots(for: [work], among: [work], bots: bots)["m::work"]?.name, "GOAT", "else the main bot")
    }

    // MARK: - Parents

    /// A launcher whose machine is named is on that machine or not here.
    func testANamedMachineIsTheOnlyOneSearchedForTheLauncher() {
        let lead = thread("a::lead", machine: "a")
        let there = thread("b::one", machine: "b", by: ThreadLaunchOrigin(kind: "launch", threadID: "lead", environmentID: "a"))
        let gone = thread("b::two", machine: "b", by: ThreadLaunchOrigin(kind: "launch", threadID: "lead", environmentID: "c"))
        let index = ThreadsViewModel.LiveThreadsLookupIndex(threads: [lead, there, gone])
        XCTAssertEqual(index.parentByChildID, ["b::one": "a::lead"])
        XCTAssertEqual(ThreadListPartition.foldableAncestors(of: [there, gone], from: [lead], allowedMachineID: nil).map(\.id), ["a::lead"])
        XCTAssertEqual(ThreadListPartition.foldableDescendants(of: [lead], from: [there, gone]).map(\.id), ["b::one"])
    }

    // MARK: - Rows

    func testAnIdleThreadWithAnOpenRequestStaysAboveTheShelf() {
        let layout = ThreadListPartition.build(input([thread("asks", status: .request), thread("idle")]))
        XCTAssertEqual(layout.rows.map(\.id), ["asks"])
        XCTAssertEqual(layout.settledCount, 1)
    }

    func testAThreadIsCountedInTheGroupThatItsHostPutsItIn() {
        XCTAssertNil(LiveGoatCoreClientFrames.mainGroupKey(thread("saved")), "a thread saved without its place is in no known group")
        XCTAssertEqual(LiveGoatCoreClientFrames.mainGroupKey(thread("one", project: "a")), "project:a")
        var loose = thread("loose")
        loose.place = ThreadPlace()
        XCTAssertEqual(LiveGoatCoreClientFrames.mainGroupKey(loose), "other")
        var orphan = thread("orphan", project: "a", by: ThreadLaunchOrigin(kind: "launch", threadID: "lead"))
        orphan.isOwnerGone = true
        XCTAssertEqual(LiveGoatCoreClientFrames.mainGroupKey(orphan), "thread:lead")
    }

    private final class LockedLines: @unchecked Sendable {
        private let lock = NSLock()
        private var held: [String] = []
        var lines: [String] { lock.withLock { held } }
        func add(_ line: String) { lock.withLock { held.append(line) } }
    }
}
