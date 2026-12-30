import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Mark all as read covers every Priority row and reaches the host, and a thread that was read never comes back into
/// Priority by itself.
@MainActor
final class MarkAllReadPriorityTests: XCTestCase {
    private typealias Host = LaunchedHost

    private final class Reads: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [String: Int] = [:]
        private var calls = 0
        var seqs: [String: Int] { lock.withLock { stored } }
        var callCount: Int { lock.withLock { calls } }
        func answer(_ method: String, _ json: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            let params = LiveGoatCoreClientProjections.parseJSONObject(json) ?? [:]
            let entries = method == "mark_read" ? [params] : (params["entries"] as? [[String: Any]] ?? [])
            lock.withLock {
                if method.hasPrefix("mark_read") { calls += 1 }
                for entry in entries {
                    if let id = entry["threadId"] as? String, let seq = entry["seq"] as? Int { stored[id] = seq }
                }
            }
            return (true, #"{"markReadMany":{"failed":[]}}"#, nil, nil)
        }
    }

    private final class Groups: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [String] = []
        var keys: [String] { lock.withLock { stored } }
        func answer(_ method: String, _ json: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            if method == "mark_group_read", let key = LiveGoatCoreClientProjections.parseJSONObject(json)?["groupKey"] as? String {
                lock.withLock { stored.append(key) }
            }
            return (true, #"{"markReadMany":{"failed":[]}}"#, nil, nil)
        }
    }

    private func connect(_ cards: [[String: Any]]) async throws -> (Host, Reads) {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), reads = Reads()
        host.fake.rpcStructuredResponder = { reads.answer($0, $1) }
        await host.emit(["type": "host_status", "markReadMany": true])
        await host.emit(["type": "cards_changed", "cards": cards])
        return (host, reads)
    }

    /// Draws the list as the tab does, and gives the rows of Priority.
    @discardableResult
    private func draw(_ viewModel: ThreadsViewModel, _ host: Host) async -> (threads: [ThreadSummary], priority: [String]) {
        let threads = host.client.frames.liveThreads()
        viewModel.noteWorkspaceThreads(threads)
        await viewModel.loadLifecycle(threads: threads, client: host.client)
        let layout = viewModel.layout(threads: threads, selectedThreadID: nil)
        viewModel.notePriorityRows(layout.settledByPriorityID)
        return (threads, layout.priorityThreadIDs)
    }

    private func unread(_ count: Int) -> [[String: Any]] {
        (0 ..< count).map { Host.card("t\($0)", unread: true, seq: 7) }
    }

    // MARK: Threads behind Show more

    func testMarkAllAsReadReachesTheHostForRowsBehindShowMore() async throws {
        let (host, reads) = try await connect(unread(25))
        let viewModel = ThreadListFixtures.viewModel()
        let drawn = await draw(viewModel, host)
        await viewModel.markAllRead(threads: drawn.threads, client: host.client, refresh: {})
        XCTAssertEqual(reads.seqs.count, 25)
        XCTAssertEqual(reads.callCount, 1, "one call for all threads of one computer")
    }

    /// The threads that were read settle later. That must not bring older unread ones up into their places.
    func testNoOlderThreadMovesUpIntoPriorityWhenTheReadOnesSettle() async throws {
        let (host, _) = try await connect(unread(25))
        let viewModel = ThreadListFixtures.viewModel()
        let drawn = await draw(viewModel, host)
        await viewModel.markAllRead(threads: drawn.threads, client: host.client, refresh: {})
        let settled = host.client.frames.liveThreads().filter { $0.unreadCount == 0 }.map { thread in
            Host.card(HostScopedThreadID.rawThreadID(from: thread.id), seq: 8).merging(["settledOverride": "settled"]) { $1 }
        }
        await host.emit(["type": "cards_changed", "cards": settled])
        let after = await draw(viewModel, host).priority
        XCTAssertEqual(after, [])
    }

    /// A new host sends active threads first and only counts the rest, so unread threads can be missing from the list.
    func testMarkAllAsReadReachesUnreadThreadsThatAreNotLoaded() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), groups = Groups()
        host.fake.rpcStructuredResponder = { groups.answer($0, $1) }
        await host.emit(["type": "host_status", "markReadMany": true])
        await host.emit(["type": "cards_changed", "cards": [Host.card("a", unread: true, seq: 7).merging(["projectId": "p"]) { $1 }]])
        var frame = Host.rollups("p", total: 60, unread: 41, latestSeq: 77)
        frame["rows"] = [["groupKey": "project:p", "kind": "project", "projectId": "p", "total": 60, "running": 0, "needsYou": 0,
                          "failedUnread": 0, "unread": 41, "latestSeq": 77] as [String: Any]]
        await host.emit(frame)
        let viewModel = ThreadListFixtures.viewModel()
        let drawn = await draw(viewModel, host)
        await viewModel.markAllRead(threads: drawn.threads, client: host.client, refresh: {})
        XCTAssertEqual(groups.keys, ["project:p"])
    }

    // MARK: Threads that were read

    /// Web rebuilds its holds from the rows it shows (sidebarPartitionCache.ts), so a hold ends when its row leaves.
    func testAReadThreadDoesNotReturnToPriorityWhenItIsUnsettledLater() async throws {
        let (host, _) = try await connect([Host.card("a", unread: true, seq: 7)])
        let viewModel = ThreadListFixtures.viewModel()
        await draw(viewModel, host)
        func show(_ override: String, seq: Int) async -> [String] {
            await host.emit(["type": "card_changed", "card": Host.card("a", seq: seq).merging(["settledOverride": override]) { $1 }])
            return await draw(viewModel, host).priority
        }
        let settled = await show("settled", seq: 8)
        XCTAssertEqual(settled, [])
        let unsettled = await show("active", seq: 9)
        XCTAssertEqual(unsettled, [])
    }

    /// A new client knows no visits. The card says that the thread was read, and that is enough.
    func testAReadThreadStaysOutOfPriorityAfterARestart() async throws {
        let (host, _) = try await connect([Host.card("a", seq: 7).merging([
            "status": "failed", "latestRunCompletedAt": "2026-12-24T07:30:00Z",
            "snoozedAt": "2026-12-24T07:00:00Z", "snoozedUntil": "2027-03-01T07:00:00Z",
        ]) { $1 }])
        let drawn = await draw(ThreadListFixtures.viewModel(), host)
        XCTAssertEqual(drawn.priority, [])
    }

    /// It settles while it is still unread, and is read after that. Web keeps such a row until it is let go.
    func testAThreadThatSettledWhileUnreadKeepsItsPlaceWhenItIsRead() async throws {
        let (host, _) = try await connect([Host.card("a", unread: true, seq: 7)])
        let viewModel = ThreadListFixtures.viewModel()
        await draw(viewModel, host)
        for isUnread in [true, false] {
            let card = Host.card("a", unread: isUnread, seq: 8).merging(["settledOverride": "settled"]) { $1 }
            await host.emit(["type": "card_changed", "card": card])
            let shown = await draw(viewModel, host).priority
            XCTAssertEqual(shown, [Host.scoped("a")], "unread \(isUnread)")
        }
    }

    func testASearchKeepsThePlacesInPriority() async throws {
        let (host, _) = try await connect([Host.card("a", unread: true, seq: 7)])
        let viewModel = ThreadListFixtures.viewModel()
        await draw(viewModel, host)
        await host.emit(["type": "card_changed", "card": Host.card("a", seq: 8)])
        viewModel.openSearch(entryOffset: nil)
        viewModel.searchQuery = "a"
        await draw(viewModel, host)
        viewModel.cancelSearch()
        let after = await draw(viewModel, host).priority
        XCTAssertEqual(after, [Host.scoped("a")])
    }

    /// Its card still says unread for a moment, and another row that leaves meanwhile must not hold it again.
    func testAThreadThatWasLetGoIsNotHeldAgainBeforeItsCardSaysRead() async throws {
        let (host, _) = try await connect([Host.card("a", unread: true, seq: 7), Host.card("b", unread: true, seq: 7)])
        let viewModel = ThreadListFixtures.viewModel()
        await draw(viewModel, host)
        await host.emit(["type": "card_changed", "card": Host.card("b", seq: 8)])
        await draw(viewModel, host)
        viewModel.releasePriorityHolds(["a", "b"].map(Host.scoped))
        let between = await draw(viewModel, host).priority
        XCTAssertEqual(between, [Host.scoped("a")])
        await host.emit(["type": "card_changed", "card": Host.card("a", seq: 8)])
        let after = await draw(viewModel, host).priority
        XCTAssertEqual(after, [])
    }

    // MARK: A computer that is away

    func testAReadMadeWhileTheComputerIsAwayIsSentWhenItIsBack() async throws {
        let (host, reads) = try await connect([Host.card("a", unread: true, seq: 7)])
        let viewModel = ThreadListFixtures.viewModel()
        await draw(viewModel, host)
        await host.goAway()
        let drawn = await draw(viewModel, host)
        await viewModel.markAllRead(threads: drawn.threads, client: host.client, refresh: {})
        XCTAssertEqual(reads.seqs, [:])
        let again = await host.connectAgain()
        await again.sayHello(["launch_pages/1"])
        await again.emit(["type": "host_status", "markReadMany": true])
        await again.emit(["type": "cards_changed", "cards": [Host.card("a", unread: true, seq: 7)]])
        XCTAssertEqual(reads.seqs, ["a": 7])
    }

    func testABotChatReadWhileItsComputerIsAwayIsSentWhenItIsBack() async throws {
        let (host, reads) = try await connect([Host.card("chat", unread: true, seq: 7)])
        await host.goAway()
        try await host.client.goatBotMarkRead(botID: Host.scoped("bot"), chatID: "chat", visitedAt: Date())
        XCTAssertEqual(reads.seqs, [:])
        let again = await host.connectAgain()
        await again.sayHello(["launch_pages/1"])
        await again.emit(["type": "host_status", "markReadMany": true])
        await again.emit(["type": "cards_changed", "cards": [Host.card("chat", unread: true, seq: 7)]])
        XCTAssertEqual(reads.seqs, ["chat": 7])
    }

    /// The app closes before the computer is back.
    func testAWaitingReadIsSentAfterARestart() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("waiting-reads-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: file) }
        func target(_ id: String, _ seq: UInt64) -> ThreadReadTarget {
            ThreadReadTarget(scopedID: Host.scoped(id), environmentID: Host.env, rawThreadID: id, machine: nil, sequence: seq, hostTimeMs: nil)
        }
        let before = LiveThreadReadQueue(fileURL: file)
        XCTAssertEqual(before.note([target("a", 7), target("b", 9)]), [])
        XCTAssertEqual(before.note([target("b", 4)]), [], "an older read does not replace a newer one")
        XCTAssertTrue(before.nextCommands().isEmpty, "nobody is connected")
        let after = LiveThreadReadQueue(fileURL: file)
        XCTAssertEqual(after.sequences, [Host.scoped("a"): 7, Host.scoped("b"): 9])
        after.hostReady(Host.env, socketID: "s", status: LiveHostStatusCapabilities(markReadMany: true))
        let command = try XCTUnwrap(after.nextCommands().first)
        XCTAssertEqual(command.method, "mark_read_many")
        _ = after.finish(command, answer: #"{"markReadMany":{"failed":[]}}"#, errorCode: nil, isOnline: { _ in true }) { read in
            XCTAssertEqual(read.count, 2)
            XCTAssertEqual(after.sequences.count, 2, "the cards change while the reads still cover them")
        }
        XCTAssertTrue(LiveThreadReadQueue(fileURL: file).isEmpty)
    }

    /// Otherwise the second test run on a Mac starts with the reads of the first.
    func testTheQueueOfTheAppIsNotSavedDuringTests() {
        func live() -> LiveThreadReadQueue { .live(bundleIdentifier: "si.goat.mobile.waiting-reads-test") }
        let queue = live()
        _ = queue.note([ThreadReadTarget(scopedID: Host.scoped("a"), environmentID: Host.env, rawThreadID: "a", machine: nil, sequence: 7, hostTimeMs: nil)])
        queue.noteWakeSeen(Host.scoped("a"), atMs: 1)
        XCTAssertTrue(live().isEmpty)
        XCTAssertEqual(live().wakesSeen, [:])
    }

    /// It comes back sooner than a machine that failed is asked again.
    func testALinkedMachineThatWasKnownToBeAwayIsAskedAsSoonAsItIsBack() throws {
        let queue = LiveThreadReadQueue(fileURL: nil)
        let machine = ThreadReadTarget.Machine(nodeID: "node", name: "Mini")
        _ = queue.note([ThreadReadTarget(scopedID: "node::a", environmentID: Host.env, rawThreadID: "a", machine: machine, sequence: 7, hostTimeMs: nil)])
        queue.hostReady(Host.env, socketID: "s", status: LiveHostStatusCapabilities(remoteMarkRead: true))
        let command = try XCTUnwrap(queue.nextCommands().first)
        _ = queue.finish(command, answer: nil, errorCode: "unavailable", isOnline: { _ in false })
        XCTAssertTrue(queue.nextCommands().isEmpty)
        XCTAssertTrue(queue.hostSpoke(Host.env, isOnline: { _ in true }))
        XCTAssertEqual(queue.nextCommands().count, 1)
    }

    /// The host reads a whole project at once, and pinned threads are left out of Mark all as read.
    func testAProjectWithAPinnedUnreadThreadIsNotReadAsAWhole() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), groups = Groups()
        host.fake.rpcStructuredResponder = { groups.answer($0, $1) }
        let place = ["projectId": "p"]
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("a", unread: true, seq: 7).merging(place) { $1 },
            Host.card("b", unread: true, seq: 7).merging(place) { $1 }.merging(["pinnedAt": "2026-12-24T07:00:00Z"]) { $1 },
        ]])
        await host.emit(projectRollup(unread: 41))
        let viewModel = ThreadListFixtures.viewModel()
        let drawn = await draw(viewModel, host)
        XCTAssertEqual(drawn.threads.filter(\.isPinned).map(\.id), [Host.scoped("b")])
        await viewModel.markAllRead(threads: drawn.threads, client: host.client, refresh: {})
        XCTAssertEqual(groups.keys, [])
    }

    private func projectRollup(unread: Int) -> [String: Any] {
        var frame = Host.rollups("p", total: 60, unread: unread, latestSeq: 77)
        frame["rows"] = [["groupKey": "project:p", "kind": "project", "projectId": "p", "total": 60, "running": 0, "needsYou": 0,
                          "failedUnread": 0, "unread": unread, "latestSeq": 77] as [String: Any]]
        return frame
    }

    // MARK: Older and newer reads

    func testAnOlderReadDoesNotHideANewerReply() async throws {
        let (host, reads) = try await connect([Host.card("a", unread: true, seq: 7)])
        let viewModel = ThreadListFixtures.viewModel()
        let drawn = await draw(viewModel, host)
        await host.emit(["type": "card_changed", "card": Host.card("a", unread: true, seq: 9)])
        await viewModel.markAllRead(threads: drawn.threads, client: host.client, refresh: {})
        XCTAssertEqual(reads.seqs, ["a": 7])
        let after = await draw(viewModel, host).priority
        XCTAssertEqual(after, [Host.scoped("a")])
    }
}
