import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 31, lane L4: a running turn writes more than one page between two refreshes, and what the reader had loaded stays.
@MainActor
final class Build31HistoryOscillationTests: XCTestCase {
    private func numbers(_ vm: ThreadDetailViewModel) -> [Int] {
        vm.messages.compactMap { $0.body.hasPrefix("Message ") ? Int($0.body.dropFirst(8)) : nil }
    }

    /// The screen refreshes on this, as ThreadScreenFocusEffects does in the app.
    private func follow(_ vm: ThreadDetailViewModel) {
        let token = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: .main) { note in
            nonisolated(unsafe) let info = note.userInfo
            MainActor.assumeIsolated { vm.handleLiveThreadNotification(info) }
        }
        addTeardownBlock { NotificationCenter.default.removeObserver(token) }
    }

    /// A thread whose reader loaded three older pages. The lines between two refreshes take longer than a refresh waits.
    private func open(_ count: Int, older pages: Int = 3) async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...count))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        for _ in 0..<pages { await vm.loadOlderHistory() }
        host.client.threadOpens.timing.gapWait = .milliseconds(50)
        host.client.threadOpens.timing.pageTimeout = .seconds(20)
        return (host, vm)
    }

    /// The report: 4 pages, 1 page, 5 pages, 1 page, 6 pages.
    func testRapidNewestPagesNeverTakeTheOlderPagesAway() async throws {
        let (host, vm) = try await open(500)
        follow(vm)
        XCTAssertEqual(numbers(vm).first, 101)
        var seen: [Int] = [numbers(vm).count]
        for head in stride(from: 700, through: 1_300, by: 200) {
            host.bridge.setLog(SlowNetHost.messages(1...head))
            host.bridge.holdsOlderPages = true
            await vm.refreshInPlace(afterSave: false, isAsked: true)
            seen.append(numbers(vm).count)
            XCTAssertEqual(numbers(vm).first, 101, "\(head): what the reader loaded is still there")
            XCTAssertEqual(numbers(vm).last, head, "\(head): and the newest message shows at once")
            XCTAssertEqual(vm.oldestHistorySeq, 101, "\(head)")
            host.bridge.holdsOlderPages = false
            host.bridge.answerHeldPages()
            await eventually("\(head): the lines between arrive") { self.numbers(vm) == Array(101...head) }
            seen.append(numbers(vm).count)
        }
        XCTAssertEqual(seen, seen.sorted(), "the feed only grows")
    }

    func testAFullyLoadedThreadNeverOffersEarlierMessagesAgain() async throws {
        let (host, vm) = try await open(250)
        XCTAssertFalse(vm.hasMoreHistory)
        for head in [450, 700, 950] {
            host.bridge.setLog(SlowNetHost.messages(1...head))
            host.bridge.holdsOlderPages = true
            await vm.refreshInPlace(afterSave: false, isAsked: true)
            XCTAssertFalse(vm.hasMoreHistory, "\(head): nothing is before the first message")
            XCTAssertEqual(numbers(vm).first, 1, "\(head)")
        }
    }

    /// First open: the reader dragged up a little and has loaded nothing yet.
    func testAReaderWhoLeftTheEndKeepsWhatIsLoaded() async throws {
        let (host, vm) = try await open(500, older: 0)
        XCTAssertEqual(numbers(vm).first, 401)
        vm.updateFeedEnd(contentFits: false, nearEnd: false, following: false)
        for head in [700, 1_000] {
            host.bridge.setLog(SlowNetHost.messages(1...head))
            host.bridge.holdsOlderPages = true
            await vm.refreshInPlace(afterSave: false, isAsked: true)
            XCTAssertEqual(numbers(vm).first, 401, "\(head)")
        }
    }

    /// The thread on screen keeps its page across a gap also while it is followed.
    func testTheThreadOnScreenKeepsItsPageAcrossAGap() async throws {
        let (host, vm) = try await open(200, older: 0)
        host.client.focusThreadSurface(threadID: SlowNetHost.threadID, machineID: "env-1")
        host.bridge.setLog(SlowNetHost.messages(1...400))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm).first, 101)
        XCTAssertEqual(numbers(vm).last, 400)
    }

    /// Two refreshes overlap, and the older answer comes last. The log did not get shorter.
    func testAnAnswerThatComesLateTakesNothingAway() async throws {
        let (host, vm) = try await open(500)
        host.bridge.answersPages = false
        // Another size: two equal reads would share one answer.
        let slow = Task { try await host.client.loadThread(threadID: SlowNetHost.threadID, machineID: "env-1", limit: 30) }
        await eventually("the slow page is asked for") { host.bridge.newestPages.count == 2 }
        host.bridge.answersPages = true
        host.bridge.setLog(SlowNetHost.messages(1...560))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm).last, 560)
        host.bridge.setLog(SlowNetHost.messages(1...510))
        host.bridge.answerHeldPages()
        _ = try await slow.value
        host.bridge.setLog(SlowNetHost.messages(1...570))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), Array(101...570))
    }

    /// A log that really starts again, asked for after the last answer, replaces everything.
    func testALogThatStartsAgainReplacesTheOldOne() async throws {
        let (host, vm) = try await open(500)
        host.bridge.setLog(SlowNetHost.messages(1...20))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), Array(1...20))
        XCTAssertFalse(vm.hasMoreHistory)
    }

    /// Other threads never push out one that a screen still shows, covered or not.
    func testOtherThreadsDoNotPushOutACoveredOne() async throws {
        let (host, vm) = try await open(900)
        for other in 2...20 {
            _ = host.client.historyPages.mergeLatestPageParsed(scopedThreadID: "env-1::thr-\(other)", pageJSON: SlowNetHost.page(SlowNetHost.messages(1...100)))
            host.client.historyPages.beginReadingBack(scopedThreadID: "env-1::thr-\(other)")
        }
        host.bridge.setLog(SlowNetHost.messages(1...950))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), Array(501...950))
    }

    /// A memory warning frees what no screen shows. On a slow link the reader would look at the newest page alone for a while.
    func testAMemoryWarningKeepsTheThreadOfAnOpenScreen() async throws {
        let (host, vm) = try await open(900)
        _ = host.client.historyPages.mergeLatestPageParsed(scopedThreadID: "env-1::thr-2", pageJSON: SlowNetHost.page(SlowNetHost.messages(1...100)))
        host.client.historyPages.clearAll()
        XCTAssertNil(host.client.historyPages.readingPosition(scopedThreadID: "env-1::thr-2"))
        host.bridge.setLog(SlowNetHost.messages(1...950))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm), Array(501...950))
    }

    func testARefreshAfterTheStoreLostTheThreadReadsItAgain() async throws {
        let (host, vm) = try await open(900)
        vm.updateFeedEnd(contentFits: false, nearEnd: false, following: false)
        XCTAssertEqual(numbers(vm).first, 501)
        host.client.historyPages.clearThread("env-1::thr-1")
        XCTAssertNil(host.client.historyPages.readingPosition(scopedThreadID: "env-1::thr-1"))
        host.bridge.setLog(SlowNetHost.messages(1...950))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertLessThanOrEqual(try XCTUnwrap(numbers(vm).first), 501)
        XCTAssertEqual(numbers(vm).last, 950)
        XCTAssertEqual(numbers(vm).count, 950 - (numbers(vm).first ?? 0) + 1, "without a hole")
    }

    /// And the machine cannot be reached: the shorter page saved on the device does not replace the screen.
    func testASavedPageDoesNotShortenTheScreen() async throws {
        let (host, vm) = try await open(900)
        host.client.historyPages.clearThread("env-1::thr-1")
        await host.socketState("closed")
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm).first, 501)
    }

    // MARK: A log that was written anew

    private static func page(_ range: ClosedRange<Int>, epoch: String?, text: String = "old") -> String {
        var page: [String: Any] = ["type": "page", "threadId": "t", "hasMore": range.lowerBound > 1]
        page["lines"] = range.map { seq in
            line(seq, "item.completed", ["item": ["id": "\(text)\(seq)", "type": "assistant_message", "messageId": "\(text)\(seq)", "text": text]])
        }
        page["epoch"] = epoch
        return LiveGoatCoreClientProjections.encodeJSON(page)
    }

    private func texts(_ page: ThreadParsedPage) -> Set<String> {
        Set(page.shownLines(currentRunID: nil, openRequests: 0).compactMap { ($0["item"] as? [String: Any])?["text"] as? String })
    }

    /// Its lines can have higher numbers than the old ones, touch them or lie before them. Nothing of the old log stays.
    func testAnotherEpochReplacesEverything() {
        for range in [701...800, 451...550, 1...20] {
            let store = ThreadHistoryPageStore()
            _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: Self.page(101...500, epoch: "a"), isReadingBack: true)
            let new = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: Self.page(range, epoch: "b", text: "new"))
            XCTAssertEqual(texts(new), ["new"], "\(range)")
            XCTAssertEqual(new.shownOldestSeq, UInt64(range.lowerBound), "\(range)")
            // Two answers from before come late.
            let late = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: Self.page(401...500, epoch: "a"))
            XCTAssertEqual(texts(late), ["new"], "\(range)")
            let older = store.prependOlderPageParsed(scopedThreadID: "t", requestedBeforeSeq: 101, olderPageJSON: Self.page(1...100, epoch: "a"))
            XCTAssertEqual(texts(older.page), ["new"], "\(range)")
            XCTAssertEqual(older.loadedLineCount, 0)
        }
    }

    /// A page from an older app or machine names no epoch. A line of the same number that is another line tells the logs apart.
    func testWithoutAnEpochASharedLineTellsTheLogsApart() {
        for (held, incoming) in [(nil, "b"), (nil, nil), ("a", nil)] as [(String?, String?)] {
            let store = ThreadHistoryPageStore()
            _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: Self.page(1...100, epoch: held))
            let new = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: Self.page(51...150, epoch: incoming, text: "new"))
            XCTAssertEqual(texts(new), ["new"], "\(held ?? "-") \(incoming ?? "-")")
            let same = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: Self.page(101...200, epoch: incoming, text: "new"))
            XCTAssertEqual(same.oldestSeq, 51)
        }
    }

    // MARK: While the lines between are missing

    private static func line(_ seq: Int, _ type: String, _ extra: [String: Any]) -> [String: Any] {
        (["v": 1, "seq": seq, "type": type, "at": "2026-12-22T01:00:00Z", "runId": "r1"] as [String: Any]).merging(extra) { _, new in new }
    }

    /// What was open before the gap may be settled inside it, so it is not asked again.
    func testARequestFromBeforeTheGapIsNotAskedAgain() async throws {
        let (host, vm) = try await open(300, older: 1)
        func log(_ head: Int) -> [[String: Any]] {
            var lines = SlowNetHost.messages(1...head)
            lines[304] = Self.line(305, "request.opened", ["requestId": "req-1", "kind": "approval", "summary": "Run make clean"])
            if head > 400 { lines[399] = Self.line(400, "request.resolved", ["requestId": "req-1", "outcome": "accept"]) }
            return lines
        }
        host.bridge.setLog(log(310))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertTrue(vm.hasOpenApproval)
        host.bridge.setLog(log(600))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm).first, 101)
        XCTAssertFalse(vm.hasOpenApproval, "it was answered in the lines that are missing")
        // The machine says that something still waits, so it may be this one.
        host.sendCard(["openAsks": 1])
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertTrue(vm.hasOpenApproval)
    }

    /// One request was answered in the missing lines, and another one waits in the newest. The machine counts one.
    func testAnotherOpenRequestDoesNotBringAnAnsweredOneBack() async throws {
        let (host, vm) = try await open(300, older: 1)
        func log(_ head: Int) -> [[String: Any]] {
            var lines = SlowNetHost.messages(1...head)
            lines[304] = Self.line(305, "request.opened", ["requestId": "req-1", "kind": "approval", "summary": "Run make clean"])
            if head > 590 {
                lines[399] = Self.line(400, "request.resolved", ["requestId": "req-1", "outcome": "accept"])
                lines[589] = Self.line(590, "request.opened", ["requestId": "req-2", "kind": "approval", "summary": "Run make install"])
            }
            return lines
        }
        host.bridge.setLog(log(310))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        host.bridge.setLog(log(600))
        host.sendCard(["openAsks": 1])
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(numbers(vm).first, 101)
        XCTAssertEqual(vm.messages.filter { $0.inlineApproval != nil && $0.inlineApproval?.resolutionLabel == nil }.count, 1)
    }

    /// A plan above the gap can be read. Whether it was answered is in the lines that are missing.
    func testAPlanFromBeforeTheGapCannotBeApproved() async throws {
        let (host, vm) = try await open(300, older: 1)
        func log(_ head: Int) -> [[String: Any]] {
            var lines = SlowNetHost.messages(1...300) + (301...head).map(Self.call)
            lines[304] = Self.line(305, "item.completed", ["item": ["id": "plan", "type": "proposed_plan", "markdown": "# The plan"]])
            return lines
        }
        host.bridge.setLog(log(310))
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertTrue(ThreadProposedPlanDetector.hasActionableProposedPlan(in: vm.messages))
        host.bridge.setLog(log(600))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertFalse(ThreadProposedPlanDetector.hasActionableProposedPlan(in: vm.messages))
        XCTAssertTrue(vm.messages.contains { $0.body.contains("The plan") })
    }

    // MARK: The turn that runs

    private func groups(_ vm: ThreadDetailViewModel) -> [ThreadWorkToggleModel] {
        (vm.feedDetail.map { vm.feedState.rows(for: vm.feedState.resolved(for: $0)) } ?? []).compactMap { if case .workToggle(let row) = $0 { row } else { nil } }
    }

    /// The page starts after the line that says the turn started. Its work showed only while a tool ran, and folded away between two of them.
    func testATurnThatRunsStaysOpenWithoutItsFirstLine() async throws {
        let started = Date(timeIntervalSince1970: 1_766_365_200)
        let named: [String: Any] = ["status": "running", "activeRunId": "r1", "activeRunStartedAt": ISO8601DateFormatter().string(from: started)]
        let cards: [[String: Any]] = [
            named,
            // It works on while a request waits. The second machine names itself in its cards.
            named.merging(["openAsks": 1]) { _, new in new },
            named.merging(["openAsks": 1, "machine": ["nodeId": "node-1", "name": "Studio"]]) { _, new in new },
        ]
        for card in cards {
            let host = try await SlowNetHost()
            host.sendCard(card)
            host.bridge.setLog([Self.line(1, "run.started", [:])] + (2...300).map(Self.call))
            let vm = host.screen()
            await vm.load()
            await vm.waitForLiveRefreshIdle()
            XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.runID, "r1")
            XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.status, .running)
            XCTAssertEqual(vm.feedDetail?.feed?.activeWorkStartedAt, started)
            XCTAssertEqual(groups(vm).count, 1, "its calls show")
            XCTAssertTrue(vm.isStreamingActive)
        }
    }

    /// Wi-Fi changes to cellular. The turn looks the same without a connection, or the row being read folds away.
    func testATurnThatRunsStaysOpenWhenTheConnectionDrops() async throws {
        let host = try await SlowNetHost()
        host.sendCard(["status": "running", "activeRunId": "r1"])
        host.bridge.setLog([Self.line(1, "run.started", [:])] + (2...300).map(Self.call))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(groups(vm).count, 1)
        await host.socketState("closed")
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.runID, "r1")
        XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.status, .running)
        XCTAssertEqual(groups(vm).count, 1, "its calls still show")
    }

    /// The card can still name a run whose end the log has.
    func testATurnThatEndedIsNotRunningBecauseOfItsCard() async throws {
        let host = try await SlowNetHost()
        host.sendCard(["status": "running", "activeRunId": "r1"])
        host.bridge.setLog([Self.line(1, "run.started", [:])] + (2...299).map(Self.call) + [Self.line(300, "run.finished", ["outcome": "completed"])])
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.status, .completed)
        XCTAssertNil(vm.feedDetail?.feed?.activeWorkStartedAt)
    }

    /// One turn ended and the next one started in the lines that are missing.
    func testATurnThatStartedInsideAGapRuns() async throws {
        let host = try await SlowNetHost()
        func log(_ head: Int) -> [[String: Any]] {
            (1...head).map { seq in
                var line = Self.call(seq)
                line["runId"] = seq <= 250 ? "r1" : "r2"
                if seq == 1 || seq == 251 { line["type"] = "run.started"; line["item"] = nil }
                if seq == 250 { line["type"] = "run.finished"; line["item"] = nil; line["outcome"] = "completed" }
                return line
            }
        }
        host.sendCard(["status": "running", "activeRunId": "r1"])
        host.bridge.setLog(log(200))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        await vm.loadOlderHistory()
        XCTAssertFalse(vm.hasMoreHistory)
        host.client.threadOpens.timing.gapWait = .milliseconds(50)
        host.sendCard(["status": "running", "activeRunId": "r2"])
        host.bridge.setLog(log(500))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertTrue(vm.isStreamingActive)
        XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.runID, "r2")
        XCTAssertEqual(vm.feedDetail?.feed?.latestRun?.status, .running)
        XCTAssertFalse(vm.hasMoreHistory)
    }

    /// The missing lines are named where they are, and the page saved for the next start has no hole.
    func testAGapSaysThatMessagesAreMissing() async throws {
        let (host, vm) = try await open(500)
        follow(vm)
        func notices() -> [String] {
            (vm.feedDetail?.feed?.entries ?? []).compactMap { if case .activity(let row) = $0, row.kind == .systemNotice { row.id } else { nil } }
        }
        host.bridge.setLog(SlowNetHost.messages(1...800))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertEqual(notices().count, 1)
        let entries = try XCTUnwrap(vm.feedDetail?.feed?.entries.map(\.id))
        XCTAssertEqual(entries.firstIndex(of: try XCTUnwrap(notices().first)), entries.firstIndex(of: "m701").map { $0 - 1 }, "right before the newest lines")
        await eventually("the newest page is saved") {
            ThreadHistoryPageMerger.extractPageMeta(from: host.bridge.savedPage("thr-1")).lines.first?["seq"] as? Int == 701
        }
        host.bridge.holdsOlderPages = false
        host.bridge.answerHeldPages()
        await eventually("the lines between arrive") { self.numbers(vm) == Array(101...800) }
        XCTAssertEqual(notices(), [])
    }

    /// A page can hold few lines, because the machine cuts it at 1 MB. Many gaps in a row do not push the oldest lines out.
    func testManyGapsKeepTheOldestLines() {
        let store = ThreadHistoryPageStore()
        func page(_ range: ClosedRange<Int>) -> String { SlowNetHost.page(SlowNetHost.messages(range), hasMore: true) }
        _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: page(101...200))
        store.beginReadingBack(scopedThreadID: "t")
        for step in 1...12 {
            let start = 200 + step * 50
            let shown = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: page(start...start + 9))
            XCTAssertEqual(shown.shownOldestSeq, 101, "\(step)")
        }
    }

    /// Each refresh finds a new gap on a slow link. The lines between are read one page after the other, or they would slow each other down.
    func testRefreshesDuringAGapAskForItsLinesOnce() async throws {
        let (host, vm) = try await open(500)
        host.bridge.holdsOlderPages = true
        let before = host.bridge.pages.count
        for head in [800, 1_000, 1_200, 1_400] {
            host.bridge.setLog(SlowNetHost.messages(1...head))
            await vm.refreshInPlace(afterSave: false, isAsked: true)
        }
        XCTAssertEqual(host.bridge.pages.count - before, 5, "four newest pages and one for the lines between")
        XCTAssertEqual(numbers(vm).first, 101)
    }

    /// Two refreshes find the same gap. The answer of the one that asked for its lines is dropped, and the other one shows them.
    func testARefreshThatJoinedAReadOfTheGapShowsItsLines() async throws {
        let (host, vm) = try await open(500)
        follow(vm)
        host.client.threadOpens.timing.gapWait = .seconds(20)
        host.bridge.setLog(SlowNetHost.messages(1...800))
        host.bridge.holdsOlderPages = true
        let asked = host.bridge.pages.count
        let first = Task { try await host.client.loadThread(threadID: SlowNetHost.threadID, machineID: "env-1", limit: 30) }
        await eventually("the lines between are asked for") { host.bridge.pages.count == asked + 2 }
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        XCTAssertLessThan(numbers(vm).count, 700)
        host.bridge.holdsOlderPages = false
        host.bridge.answerHeldPages()
        _ = try await first.value
        await eventually("the screen shows them") { self.numbers(vm) == Array(101...800) }
    }

    /// The lines between two stretches arrive while a newer gap is open. The two become one, with nothing twice and no mark.
    func testStretchesThatReachEachOtherBecomeOne() {
        let store = ThreadHistoryPageStore()
        func page(_ range: ClosedRange<Int>) -> String { SlowNetHost.page(SlowNetHost.messages(range), hasMore: true) }
        _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: page(101...200))
        store.beginReadingBack(scopedThreadID: "t")
        _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: page(701...800))
        _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: page(1_301...1_400))
        let joined = store.prependOlderPageParsed(scopedThreadID: "t", requestedBeforeSeq: 701, olderPageJSON: page(151...700)).page
        let seqs = joined.shownLines(currentRunID: nil, openRequests: 0).compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }
        XCTAssertEqual(seqs, Array(101...801) + Array(1_301...1_400), "one mark, at 801")
    }

    /// The reader goes further up while a gap is open.
    func testScrollingUpDuringAGapGoesOnFromTheOldestLine() async throws {
        let (host, vm) = try await open(500)
        host.bridge.setLog(SlowNetHost.messages(1...800))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        host.bridge.holdsOlderPages = false
        let loading = Task { await vm.loadOlderHistory() }
        await eventually("the reader waits") { vm.isLoadingOlderHistory }
        // The lines between were asked for already. The reader waits for the same answer.
        host.bridge.answerHeldPages()
        let loaded = await loading.value
        XCTAssertTrue(loaded)
        XCTAssertEqual(numbers(vm), Array(1...800))
        XCTAssertFalse(vm.hasMoreHistory)
    }

    // MARK: The row being read

    private static func call(_ seq: Int) -> [String: Any] {
        line(seq, "item.completed", ["item": ["id": "c\(seq)", "type": "command_execution", "command": "echo \(seq)", "status": "completed", "exitCode": 0]])
    }

    /// Earlier calls join the group at the top of the feed. It stays the same row, and stays open.
    func testAGroupKeepsItsRowWhenEarlierCallsJoinIt() async throws {
        let host = try await SlowNetHost()
        host.sendCard(["status": "running", "activeRunId": "r1"])
        host.bridge.setLog([Self.line(1, "run.started", [:])] + (2...300).map(Self.call))
        let vm = host.screen(), feed = vm.feedState
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let before = try XCTUnwrap(groups(vm).first)
        feed.toggleWorkGroup(before.groupID)
        await vm.loadOlderHistory()
        let after = try XCTUnwrap(groups(vm).first)
        XCTAssertGreaterThan(after.itemCount, before.itemCount)
        XCTAssertEqual(after.id, before.id)
        XCTAssertTrue(after.isExpanded)
        XCTAssertEqual(groups(vm).count, 1)
    }

    /// A notice splits a group. Each part keeps its own row and stays open when earlier calls join the first one.
    func testThePartsOfASplitGroupKeepTheirRows() async throws {
        let host = try await SlowNetHost()
        host.sendCard(["status": "running", "activeRunId": "r1"])
        var log = [Self.line(1, "run.started", [:])] + (2...400).map(Self.call)
        log[349] = Self.line(350, "item.completed", ["item": ["id": "note", "type": "system_notice", "severity": "warning", "message": "Slow down"]])
        host.bridge.setLog(log)
        let vm = host.screen(), feed = vm.feedState
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let before = groups(vm).map(\.groupID)
        XCTAssertEqual(before.count, 2)
        before.forEach(feed.toggleWorkGroup)
        for _ in 0..<2 {
            await vm.loadOlderHistory()
            XCTAssertEqual(groups(vm).map(\.groupID), before)
            XCTAssertEqual(groups(vm).map(\.isExpanded), [true, true])
        }
    }

    /// "Working" stands above the first loaded row. An older page moves it up, and the row below it says where the reader is.
    func testTheHeaderOfAnOpenTurnDoesNotSayWhereTheReaderIs() {
        func frames(_ rows: [(String, CGFloat)]) -> [ThreadFeedRowFrame] {
            var y: CGFloat = 0
            return rows.map { id, height in defer { y += height }; return ThreadFeedRowFrame(rowID: id, minY: y, maxY: y + height) }
        }
        let before = frames([("run-fold:r", 40), ("a", 100), ("b", 900)]), after = frames([("run-fold:r", 40), ("x", 2_000), ("a", 100), ("b", 900)])
        func top(_ headers: Set<String>) -> CGFloat {
            ThreadFeedRowFrame.place(keeping: 10, viewport: 700, before: before, after: after, arrived: [], lost: nil, headers: headers).top
        }
        XCTAssertEqual(top(["run-fold:r"]), 2_010)
        XCTAssertEqual(top([]), 10, "a turn that was opened by a tap keeps its header in place")
    }
}
