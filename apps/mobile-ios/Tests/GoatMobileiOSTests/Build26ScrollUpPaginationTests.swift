import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The log of one thread on its machine. Pages it as the host does: `read_page` counts lines it cannot decode toward the limit
/// but leaves them out (goat2-thread-store `read_page_sized_inner`), `history_backfill` reads on past them (`replay_gap.rs`), and an
/// answer over the frame limit is refused whole.
final class PagedLog: @unchecked Sendable {
    struct Request: Equatable { let method: String, before: Int, limit: Int, inherits: Bool }

    private let lock = NSLock()
    private var lines: [Int: [String: Any]] = [:]
    private var head = 0
    private var hidden: Set<Int> = []
    private var weights: [Int: Int] = [:]
    private var parent: [String: Any]?
    private var repeatsCursor = false
    private var hidesParent = false
    private var stored: [Request] = []
    static let frameLimit = 1_000

    init(_ lines: [[String: Any]] = [], undecodable: ClosedRange<Int>? = nil, weights: [Int: Int] = [:]) {
        append(lines)
        hidden = undecodable.map(Set.init) ?? []
        self.weights = weights
    }

    var requests: [Request] { lock.withLock { stored } }
    /// Requests for lines before the newest page.
    var older: [Request] { requests.filter { $0.before <= 1_000_000 } }
    func forget() { lock.withLock { stored = [] } }

    func append(_ new: [[String: Any]]) {
        lock.withLock {
            for line in new {
                guard let seq = line["seq"] as? Int else { continue }
                lines[seq] = line
                head = max(head, seq)
            }
        }
    }

    /// The thread is a fork, and this is all its parent said.
    func fork(from line: [String: Any], repeatingItsCursor: Bool = false) {
        lock.withLock { parent = line; repeatsCursor = repeatingItsCursor }
    }

    /// The machine cannot read the parent, as when its log is damaged.
    func hideParent(_ hides: Bool) { lock.withLock { hidesParent = hides } }

    typealias Answer = (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)

    func answer(_ method: String, _ params: String) -> Answer {
        guard method == "read_page" || method == "history_backfill" else { return (true, "{}", nil, nil) }
        let asked = LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]
        let raw = (asked[method == "read_page" ? "before" : "beforeSeq"] as? NSNumber)?.int64Value ?? .max
        let limit = (asked["limit"] as? Int) ?? 100, inherits = asked["includeInherited"] as? Bool == true
        return lock.withLock {
            let before = Int(min(raw, Int64(head + 1)))
            stored.append(Request(method: method, before: raw > 1_000_000 ? Int.max : Int(raw), limit: limit, inherits: inherits))
            var page: [String: Any] = ["type": method == "read_page" ? "page" : "history_backfill", "threadId": "thr-1"]
            let sent: [Int]
            if method == "read_page" {
                let taken = asked["inheritedCursor"] == nil ? Array((1..<max(1, before)).suffix(limit)) : []
                let more = (taken.first ?? 1) > 1
                sent = taken.filter { !hidden.contains($0) }
                page["hasMore"] = more
                if inherits, let parent { page["inheritedHistory"] = inherited(parent, more: more, cursor: asked["inheritedCursor"] != nil) }
            } else {
                let from = (asked["fromSeq"] as? Int) ?? 1
                let readable = (from..<max(from, before)).filter { !hidden.contains($0) }
                sent = readable.suffix(limit)
                page["hasMore"] = readable.count > limit
                if readable.count > limit { page["nextBeforeSeq"] = sent.first }
            }
            if sent.reduce(0, { $0 + (weights[$1] ?? 1) }) > Self.frameLimit {
                return (false, nil, "payload_too_large", "The answer is larger than one frame")
            }
            page["lines"] = sent.compactMap { lines[$0] }
            return (true, LiveGoatCoreClientProjections.encodeJSON(page), nil, nil)
        }
    }

    /// One turn of 1,000 lines, folded to its "Worked for" row, after two short messages.
    @MainActor static func longTurn(answer: String = "Message 1001") -> [[String: Any]] {
        let at = "2026-12-22T01:00:00Z"
        var lines = [SlowNetHost.message(1, user: true), SlowNetHost.message(2)]
        lines.append(["v": 1, "seq": 3, "type": "run.started", "runId": "long", "at": at])
        lines += (4...1_000).map { seq in
            ["v": 1, "seq": seq, "type": "item.completed", "runId": "long", "at": at, "item": [
                "id": "c\(seq)", "type": "command_execution", "command": "make \(seq)", "status": "completed",
            ]]
        }
        lines.append(["v": 1, "seq": 1_001, "type": "item.completed", "runId": "long", "at": at, "item": [
            "id": "end", "type": "assistant_message", "messageId": "end", "text": answer, "phase": "final_answer",
        ]])
        lines.append(["v": 1, "seq": 1_002, "type": "run.finished", "runId": "long", "status": "completed", "at": at])
        return lines
    }

    private func inherited(_ line: [String: Any], more: Bool, cursor: Bool) -> [String: Any] {
        if more { return ["status": "pending", "segments": []] }
        let next: [String: Any] = ["v": 1, "threadId": "thr-1", "epoch": "e2", "lineageHash": "a", "segment": 0, "through": 1]
        if hidesParent { return ["status": "incomplete", "segments": []] }
        if repeatsCursor { return ["status": "resolved", "segments": [], "nextCursor": next] }
        return ["status": "resolved", "segments": [[
            "threadId": "thr-parent", "epoch": "e1", "through": line["seq"] ?? 1, "contextLines": [], "lines": [line],
        ]]]
    }
}

extension SlowNetHost {
    func loadedScreen(log: PagedLog? = nil) async -> ThreadDetailViewModel {
        if let log { bridge.inner.rpcStructuredResponder = { log.answer($0, $1) } }
        let vm = screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        return vm
    }
}

/// Build 26: scrolling up reaches the first message of a thread, whatever lies between.
@MainActor
final class Build26ScrollUpPaginationTests: XCTestCase {
    /// Both logs count from 1, so the messages differ by ID and time.
    private static let parentLine: [String: Any] = [
        "v": 1, "seq": 1, "type": "item.completed", "at": "2026-12-21T01:00:00Z", "runId": "r0",
        "item": ["id": "before", "type": "user_message", "messageId": "before", "text": "Before the fork"],
    ]

    private func open(_ log: PagedLog) async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        let vm = await host.loadedScreen(log: log)
        return (host, vm)
    }

    /// Scrolls up until the screen says there is nothing before, at most `pages` times.
    private func scrollUp(_ vm: ThreadDetailViewModel, pages: Int = 40) async {
        for _ in 0..<pages where vm.hasMoreHistory && vm.olderHistoryError == nil { await vm.loadOlderHistory() }
    }

    private func numbers(_ vm: ThreadDetailViewModel) -> [Int] {
        vm.messages.compactMap { $0.body.hasPrefix("Message ") ? Int($0.body.dropFirst(8)) : nil }
    }

    // MARK: The ceiling

    func testScrollingUpReachesTheFirstMessageOfALongThread() async throws {
        let (_, vm) = try await open(PagedLog(SlowNetHost.messages(1...1_200)))
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...1_200), "every message, in order and without a hole")
        XCTAssertFalse(vm.hasMoreHistory)
        XCTAssertNil(vm.olderHistoryError)
    }

    func testARunFollowedLiveKeepsTheHistoryBeforeIt() async throws {
        let log = PagedLog(SlowNetHost.messages(1...400))
        let (_, vm) = try await open(log)
        for head in stride(from: 450, through: 1_500, by: 50) {
            log.append(SlowNetHost.messages(head - 49...head))
            await vm.refreshInPlace(afterSave: false, isAsked: true)
        }
        XCTAssertLessThanOrEqual(vm.messages.count, 800, "a thread nobody scrolled up keeps a limited window")
        XCTAssertTrue(vm.hasMoreHistory, "what left the window is still on the machine")
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...1_500))
    }

    func testALongForkPagesThroughItsOwnMessagesIntoItsParent() async throws {
        let log = PagedLog(SlowNetHost.messages(1...650))
        log.fork(from: Self.parentLine)
        let (_, vm) = try await open(log)
        await scrollUp(vm)
        XCTAssertEqual(vm.messages.first?.body, "Before the fork")
        XCTAssertEqual(numbers(vm).first, 1)
        XCTAssertFalse(vm.hasMoreHistory)
        XCTAssertLessThan(log.older.count, 12, "no page is read twice")
    }

    /// The parent's messages come right before the fork's first line. Without that line they would hide a hole.
    func testAForkThatGrowsKeepsItsFirstMessagesReachable() async throws {
        let log = PagedLog(SlowNetHost.messages(1...20))
        log.fork(from: Self.parentLine)
        let (_, vm) = try await open(log)
        XCTAssertEqual(vm.messages.first?.body, "Before the fork")
        for head in stride(from: 70, through: 1_220, by: 50) {
            log.append(SlowNetHost.messages(head - 49...head))
            await vm.refreshInPlace(afterSave: false, isAsked: true)
        }
        XCTAssertNotEqual(numbers(vm).first, 1, "the first lines left the window")
        XCTAssertNotEqual(vm.messages.first?.body, "Before the fork", "so the parent does not stand beside newer work")
        XCTAssertTrue(vm.hasMoreHistory)
        await scrollUp(vm)
        XCTAssertEqual(vm.messages.first?.body, "Before the fork")
        XCTAssertEqual(numbers(vm), Array(1...1_220))
    }

    // MARK: Pages that are not an ordinary page

    func testAPageTheMachineCannotDecodeIsNotTheBeginning() async throws {
        let (_, vm) = try await open(PagedLog(SlowNetHost.messages(1...600), undecodable: 101...480))
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...100) + Array(481...600))
        XCTAssertNil(vm.olderHistoryError)
    }

    func testAPageOverTheFrameLimitIsReadInSmallerPieces() async throws {
        let log = PagedLog(SlowNetHost.messages(1...300), weights: [150: 990])
        let (_, vm) = try await open(log)
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...300))
        XCTAssertNil(vm.olderHistoryError)
    }

    func testALineLargerThanAFrameDoesNotEndTheHistory() async throws {
        let (_, vm) = try await open(PagedLog(SlowNetHost.messages(1...300), weights: [150: 5_000]))
        await scrollUp(vm, pages: 60)
        XCTAssertEqual(numbers(vm), Array(1...149) + Array(151...300), "only the line no answer can carry is missing")
        XCTAssertNil(vm.olderHistoryError)
    }

    func testAParentPageThatDoesNotAdvanceSaysSoInsteadOfLoadingForever() async throws {
        let log = PagedLog(SlowNetHost.messages(1...20))
        log.fork(from: Self.parentLine, repeatingItsCursor: true)
        let (_, vm) = try await open(log)
        await scrollUp(vm)
        XCTAssertNotNil(vm.olderHistoryError, "the header offers a retry")
        XCTAssertFalse(vm.isLoadingOlderHistory)
        XCTAssertLessThan(log.older.count, 5)
    }

    func testATimeoutOffersARetryThatAsksForLess() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...400))
        let vm = await host.loadedScreen()
        host.bridge.holdsOlderPages = true
        let loaded = await vm.loadOlderHistory()
        XCTAssertFalse(loaded)
        XCTAssertNotNil(vm.olderHistoryError)
        XCTAssertFalse(vm.isLoadingOlderHistory, "the spinner ends")
        host.bridge.holdsOlderPages = false
        await vm.loadOlderHistory()
        XCTAssertNil(vm.olderHistoryError)
        XCTAssertLessThan(try XCTUnwrap(host.bridge.pages.last?.value("limit") as? Int), 100)
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...400))
        XCTAssertEqual(host.bridge.pages.last?.value("limit") as? Int, 100, "a page that arrived brings the usual size back")
    }

    func testAConnectionThatCameBackClearsTheFailedPage() async throws {
        let (host, vm) = try await open(PagedLog(SlowNetHost.messages(1...400)))
        await host.socketState("closed")
        vm.syncSocketStatus()
        await vm.loadOlderHistory()
        XCTAssertNotNil(vm.olderHistoryError)
        await host.socketState("connected")
        vm.syncSocketStatus()
        XCTAssertNil(vm.olderHistoryError, "scrolling loads again without a tap")
    }

    // MARK: The window a reader holds

    func testAMemoryTrimKeepsWhatTheReaderLoaded() async throws {
        let (host, vm) = try await open(PagedLog(SlowNetHost.messages(1...900)))
        host.client.focusThreadSurface(threadID: SlowNetHost.threadID, machineID: "env-1")
        for _ in 0..<4 { await vm.loadOlderHistory() }
        let held = numbers(vm)
        XCTAssertEqual(held.count, 500)
        _ = host.client.trimMemoryForSystemWarning()
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), held, "the messages being read stay")
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...900))
    }

    func testOtherThreadsDoNotPushOutTheOneOnScreen() async throws {
        let (host, vm) = try await open(PagedLog(SlowNetHost.messages(1...2_000)))
        host.client.focusThreadSurface(threadID: SlowNetHost.threadID, machineID: "env-1")
        for _ in 0..<15 { await vm.loadOlderHistory() }
        for other in 2...9 {
            _ = host.client.historyPages.mergeLatestPageParsed(scopedThreadID: "env-1::thr-\(other)", pageJSON: SlowNetHost.page(SlowNetHost.messages(1...100)))
        }
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm).count, 1_600)
    }

    func testAWindowThatWasDroppedIsReadAgainBeforeTheNextOlderPage() async throws {
        let (host, vm) = try await open(PagedLog(SlowNetHost.messages(1...900)))
        for _ in 0..<3 { await vm.loadOlderHistory() }
        host.client.historyPages.clearThread("env-1::thr-1")
        await vm.loadOlderHistory()
        XCTAssertEqual(numbers(vm), Array(401...900), "no hole between the older page and the newest messages")
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...900))
    }

    func testARefreshFarAheadKeepsTheOlderMessages() async throws {
        let log = PagedLog(SlowNetHost.messages(1...900))
        let (_, vm) = try await open(log)
        for _ in 0..<3 { await vm.loadOlderHistory() }
        log.append(SlowNetHost.messages(901...1_500))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), Array(501...1_500), "the app was away while the agent wrote 600 lines")
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...1_500))
    }

    /// The app was away while the agent wrote 600 lines, and the lines between do not arrive in time.
    private func openWithAGap(pageTimeout: Duration) async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...900))
        let vm = await host.loadedScreen()
        for _ in 0..<3 { await vm.loadOlderHistory() }
        host.client.threadOpens.timing.gapWait = .milliseconds(50)
        host.client.threadOpens.timing.pageTimeout = pageTimeout
        // The screen refreshes on this, as ThreadScreenFocusEffects does in the app.
        let token = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: .main) { note in
            nonisolated(unsafe) let info = note.userInfo
            MainActor.assumeIsolated { vm.handleLiveThreadNotification(info) }
        }
        addTeardownBlock { NotificationCenter.default.removeObserver(token) }
        host.bridge.setLog(SlowNetHost.messages(1...1_500))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), Array(501...900) + Array(1_401...1_500), "the new messages do not wait for the ones between, and the older ones stay")
        return (host, vm)
    }

    func testLinesBetweenThatArriveLateBringTheOlderMessagesBack() async throws {
        let (host, vm) = try await openWithAGap(pageTimeout: .seconds(20))
        host.bridge.holdsOlderPages = false
        host.bridge.answerHeldPages()
        await eventually("The older messages come back") { self.numbers(vm) == Array(501...1_500) }
    }

    func testLinesBetweenThatNeverArriveAreNotAskedForAgainAndAgain() async throws {
        let (host, vm) = try await openWithAGap(pageTimeout: .milliseconds(200))
        func asked() -> [Int] { host.bridge.pages.filter { ($0.value("before") as? Int) == 1_401 }.compactMap { $0.value("limit") as? Int } }
        await eventually("The page is asked for") { !asked().isEmpty }
        // discipline-allow: test-fixed-sleep ten times the limit of one request, in which nothing may happen
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(asked(), [500, 100], "one more try with a smaller page, then nothing until something changes")
        host.bridge.holdsOlderPages = false
        await vm.loadOlderHistory()
        XCTAssertEqual(numbers(vm).last, 1_500)
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...1_500))
    }

    /// The work of a folded turn far above the window is not what the reader scrolled to.
    func testLinesOfAnotherPlaceDoNotMoveTheReadingPosition() {
        let store = ThreadHistoryPageStore(), scoped = "env-1::thr-1"
        func page(_ range: ClosedRange<Int>) -> String { SlowNetHost.page(SlowNetHost.messages(range), hasMore: true) }
        store.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: [["runId": "r0", "fromSeq": 100, "toSeq": 150]])
        _ = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(500...599))
        let unfolded = store.mergeDeferredTurnPageParsed(scopedThreadID: scoped, runID: "r0", rangePageJSON: page(100...150)).page
        XCTAssertEqual(unfolded.oldestSeq, 500, "lines 151 to 499 are not read yet")
        XCTAssertTrue(unfolded.hasMore)
        let refreshed = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(510...609))
        XCTAssertEqual(refreshed.oldestSeq, 500)
        let next = store.prependOlderPageParsed(scopedThreadID: scoped, requestedBeforeSeq: 500, olderPageJSON: page(400...499)).page
        XCTAssertEqual(next.oldestSeq, 400)
        XCTAssertTrue(next.hasMore)
    }
    func testAThreadThatWasLeftKeepsItsPlaceUntilThreeOthersWereReadBack() {
        let store = ThreadHistoryPageStore()
        func readBack(_ thread: Int) {
            let scoped = "env-1::thr-\(thread)"
            _ = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: SlowNetHost.page(SlowNetHost.messages(1_901...2_000), hasMore: true))
            store.beginReadingBack(scopedThreadID: scoped)
            _ = store.prependOlderPageParsed(
                scopedThreadID: scoped, requestedBeforeSeq: 1_901, olderPageJSON: SlowNetHost.page(SlowNetHost.messages(1...1_900))
            )
        }
        readBack(1)
        for other in 10...30 {
            _ = store.mergeLatestPageParsed(scopedThreadID: "env-1::thr-\(other)", pageJSON: SlowNetHost.page(SlowNetHost.messages(1...100)))
        }
        XCTAssertEqual(store.cachedParsedPage(scopedThreadID: "env-1::thr-1")?.lines.count, 2_000, "opening other threads does not push it out")
        XCTAssertNotNil(store.cachedParsedPage(scopedThreadID: "env-1::thr-30"), "nor does it push out the others")
        for other in 2...4 { readBack(other) }
        XCTAssertNil(store.cachedParsedPage(scopedThreadID: "env-1::thr-1"), "the memory has a limit")
    }

    func testTwoRefreshesFarAheadLeaveNoSilentHole() {
        let store = ThreadHistoryPageStore(), scoped = "env-1::thr-1"
        func page(_ range: ClosedRange<Int>) -> String { SlowNetHost.page(SlowNetHost.messages(range), hasMore: range.lowerBound > 1) }
        func seqs(_ page: ThreadParsedPage) -> [Int] { page.lines.compactMap { $0["seq"] as? Int } }
        func back(_ before: UInt64, _ range: ClosedRange<Int>) -> ThreadParsedPage {
            store.prependOlderPageParsed(scopedThreadID: scoped, requestedBeforeSeq: before, olderPageJSON: page(range)).page
        }
        _ = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(501...600))
        store.beginReadingBack(scopedThreadID: scoped)
        _ = back(501, 401...500)
        _ = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(801...900))
        let ahead = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(1_101...1_200))
        XCTAssertEqual(seqs(ahead), Array(1_101...1_200))
        XCTAssertTrue(store.hasGap(scopedThreadID: scoped))

        // A page asked for before the refresh lands where it belongs.
        XCTAssertEqual(seqs(back(401, 301...400)), Array(1_101...1_200))
        let first = back(1_101, 901...1_100)
        XCTAssertEqual(seqs(first), Array(801...1_200))
        XCTAssertEqual(first.oldestSeq, 801)
        XCTAssertTrue(first.hasMore)
        let second = back(801, 601...800)
        XCTAssertEqual(seqs(second), Array(301...1_200))
        XCTAssertEqual(second.oldestSeq, 301)
        XCTAssertFalse(store.hasGap(scopedThreadID: scoped))

        _ = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(2_001...2_100))
        let rewound = store.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: page(501...550))
        XCTAssertEqual(seqs(rewound), Array(501...550))
        XCTAssertFalse(store.hasGap(scopedThreadID: scoped), "after a rewind the old lines are wrong")
    }

    func testASavedPageHasNoHole() async throws {
        let (host, vm) = try await open(PagedLog(SlowNetHost.messages(1...900)))
        let store = host.client.historyPages
        store.recordFoldedTurns(scopedThreadID: SlowNetHost.threadID, foldedTurns: [["runId": "r0", "fromSeq": 100, "toSeq": 150]])
        _ = store.mergeDeferredTurnPageParsed(
            scopedThreadID: SlowNetHost.threadID, runID: "r0", rangePageJSON: SlowNetHost.page(SlowNetHost.messages(100...150), hasMore: true)
        )
        let held = try XCTUnwrap(store.cachedParsedPage(scopedThreadID: SlowNetHost.threadID))
        XCTAssertEqual(held.lines.count, 151)
        let short = ThreadParsedPage(
            lines: Array(held.lines.prefix(51)) + Array(held.lines.suffix(20)), hasMore: true, oldestSeq: 881, newestSeq: 900, foldedTurns: nil
        )
        host.client.persistMergedPage(short, scoped: SlowNetHost.threadID)
        await eventually("The page is saved") {
            ThreadHistoryPageMerger.extractPageMeta(from: host.bridge.savedPage("thr-1")).lines.count == 20
        }
        XCTAssertTrue(ThreadHistoryPageMerger.extractPageMeta(from: host.bridge.savedPage("thr-1")).hasMore)
        _ = vm
    }

    func testANewestPageTheMachineCannotDecodeDoesNotEmptyTheThread() async throws {
        let (_, vm) = try await open(PagedLog(SlowNetHost.messages(1...400), undecodable: 251...400))
        XCTAssertEqual(numbers(vm).last, 250)
        await scrollUp(vm)
        XCTAssertEqual(numbers(vm), Array(1...250))
    }

    func testAParentTheMachineCannotReadIsNotTheBeginning() async throws {
        let log = PagedLog(SlowNetHost.messages(1...150))
        log.fork(from: Self.parentLine)
        log.hideParent(true)
        let (_, vm) = try await open(log)
        await scrollUp(vm)
        XCTAssertNotNil(vm.olderHistoryError)
        XCTAssertTrue(vm.hasMoreHistory)
        log.hideParent(false)
        await vm.loadOlderHistory()
        XCTAssertEqual(vm.messages.first?.body, "Before the fork", "the retry goes on from the same place")
    }

    func testARefreshDoesNotTurnAnUnreadableParentIntoTheBeginning() async throws {
        let log = PagedLog(SlowNetHost.messages(1...20))
        log.fork(from: Self.parentLine)
        log.hideParent(true)
        let (_, vm) = try await open(log)
        await scrollUp(vm)
        XCTAssertNotNil(vm.olderHistoryError)
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertTrue(vm.hasMoreHistory, "the retry in the header still asks")
        log.hideParent(false)
        await vm.loadOlderHistory()
        XCTAssertEqual(vm.messages.first?.body, "Before the fork")
    }

    // MARK: What the scroll view does with a page

    func testPagesThatShowNothingNewAreReadUntilOneDoes() async throws {
        let log = PagedLog(PagedLog.longTurn())
        let (_, vm) = try await open(log)
        let feed = ThreadFeedState()
        func rows() -> [ThreadFeedRow] { vm.feedDetail.map { feed.rows(for: feed.resolved(for: $0)) } ?? [] }
        let first = try XCTUnwrap(rows().first?.id)
        await vm.loadOlderHistory()
        XCTAssertEqual(rows().firstIndex { $0.id == first }, 0, "a page of a folded turn adds no row, so the reader has nothing to scroll to")

        log.forget()
        let seen = await vm.loadOlderHistory { rows().first?.id == first ? .sameRows : .newRows }
        XCTAssertEqual(seen, .newRows)
        XCTAssertEqual(numbers(vm).first, 1, "the messages before the turn are there")
        XCTAssertLessThan(log.older.count, 5, "the pages grow while nothing shows")
        XCTAssertLessThanOrEqual(try XCTUnwrap(log.older.map(\.limit).max()), 500)
    }

    func testPagesWithoutRowsStopAtALimit() async throws {
        let log = PagedLog(SlowNetHost.messages(1...14_000))
        let (_, vm) = try await open(log)
        log.forget()
        await vm.loadOlderHistory { .sameRows }
        XCTAssertEqual(log.older.count, ThreadDetailViewModel.maxPagesWithoutRows)
        log.forget()
        let seen = await vm.loadOlderHistory { .readerLeft }
        XCTAssertEqual(seen, .readerLeft)
        XCTAssertEqual(log.older.count, 1, "nobody waits for more")
        XCTAssertTrue(vm.hasMoreHistory)
        XCTAssertFalse(vm.isLoadingOlderHistory)
    }

    private func scrolled(top: CGFloat, content: CGFloat = 4_000) -> ThreadFeedCoarseScrollState {
        .from(.measure(offsetY: top, containerHeight: 800, contentHeight: content, insetTop: 0, insetBottom: 0))
    }

    func testALoadStartedElsewhereDoesNotTakeTheSlotForGood() {
        let tracker = ThreadFeedScrollTracker()
        XCTAssertFalse(tracker.beginOlderHistoryLoad(isLoading: true), "find in thread is loading a page")
        XCTAssertFalse(tracker.olderHistoryRequestInFlight)
        XCTAssertTrue(tracker.beginOlderHistoryLoad(isLoading: false), "the next scroll loads")
    }

    func testTheReaderAtTheTopAsksAgainAfterThePause() {
        let tracker = ThreadFeedScrollTracker(), now = Date()
        tracker.endFollow.disclosed()
        tracker.userScrolling = true
        tracker.handleGeometryChange(scrolled(top: 10))
        func wants(after seconds: TimeInterval, isLoading: Bool = false) -> Bool {
            tracker.wantsOlderHistory(isDrag: false, isLoading: isLoading, now: now.addingTimeInterval(seconds))
        }
        XCTAssertTrue(wants(after: 0))
        XCTAssertFalse(wants(after: 0, isLoading: true))
        tracker.beginOlderHistoryLoad()
        XCTAssertFalse(wants(after: 0))
        tracker.finishOlderHistoryLoad(now: now)
        XCTAssertFalse(wants(after: 0.1), "a position reported during the pause is ignored")
        XCTAssertTrue(wants(after: 0.45), "so the feed looks again after it, although nothing moved")
        tracker.handleGeometryChange(scrolled(top: 900))
        XCTAssertFalse(wants(after: 1), "a page that filled the space above ends it")
    }

    func testADragLoadsOnAFeedTooShortToScroll() {
        let tracker = ThreadFeedScrollTracker()
        tracker.handleGeometryChange(scrolled(top: 0, content: 300))
        tracker.endFollow.disclosed()
        XCTAssertFalse(tracker.wantsOlderHistory(isDrag: false, isLoading: false, now: Date()))
        XCTAssertTrue(tracker.wantsOlderHistory(isDrag: true, isLoading: false, now: Date()))

        // It scrolls by less than the distance that counts as the end, so it always follows the end.
        tracker.handleGeometryChange(scrolled(top: 0, content: 830))
        XCTAssertTrue(tracker.endFollow.isFollowing)
        XCTAssertFalse(tracker.wantsOlderHistory(isDrag: false, isLoading: false, now: Date()))
        XCTAssertTrue(tracker.wantsOlderHistory(isDrag: true, isLoading: false, now: Date()))
    }

    func testTheRowOnScreenGetsItsOldPlace() {
        func place(_ id: String, top: CGFloat, height: CGFloat) -> ThreadFeedReadingPlace { .init(rowID: id, top: top, height: height, viewport: 800) }
        let rows = [place("gone", top: -300, height: 200), place("next", top: 250, height: 100), place("read", top: -50, height: 300), place("below", top: 900, height: 50)]
        XCTAssertEqual(ThreadFeedReadingPlace.topmost(of: rows)?.rowID, "read")
        for row in [place("short", top: 200, height: 100), place("tall", top: -900, height: 2_400)] {
            let y = row.anchor.y
            XCTAssertEqual(y * row.viewport - y * row.height, row.top, accuracy: 0.01, row.rowID)
        }
        XCTAssertEqual(place("same", top: 5, height: 800).anchor, .top)
    }

    // MARK: Loads nobody scrolled for

    func testTheSearchForTheActiveBranchHasALimit() async throws {
        let log = PagedLog(SlowNetHost.messages(1...3_000))
        let (_, vm) = try await open(log)
        log.forget()
        vm.branchState.projection.isActiveBranchMissing = true
        for _ in 0..<3 {
            await vm.loadActiveBranch()
            vm.branchState.projection.isActiveBranchMissing = true
        }
        XCTAssertLessThanOrEqual(log.older.count, ThreadDetailViewModel.maxBranchSearchPages)
        XCTAssertTrue(vm.hasMoreHistory, "the reader can still scroll up")
    }
}
