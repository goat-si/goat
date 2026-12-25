import XCTest
@testable import GoatMobileiOSCore

/// Build 31: which rows stay when a page of a bot chat arrives.
@MainActor
final class Build31BotRowsTests: XCTestCase {
    private func row(
        _ id: String, _ text: String, seq: UInt64? = nil, run: String? = nil, isCopy: Bool = false, isStreaming: Bool = false
    ) -> GoatBotChatRow {
        row(id, .bot, text, seq: seq, run: run, isCopy: isCopy, isStreaming: isStreaming)
    }

    private func row(
        _ id: String, _ kind: GoatBotChatRowKind, _ text: String, seq: UInt64? = nil, run: String? = nil, isCopy: Bool = false,
        isStreaming: Bool = false, delivery: GoatBotDelivery = .sent
    ) -> GoatBotChatRow {
        var row = GoatBotChatRow(
            id: id, kind: kind, text: text, createdAt: Date(timeIntervalSince1970: 0), isStreaming: isStreaming, delivery: delivery
        )
        row.origin = GoatBotRowOrigin(seq: seq, runID: run, isCopy: isCopy)
        return row
    }

    private func rows(
        _ held: [GoatBotChatRow], _ page: [GoatBotChatRow], from start: UInt64, to newest: UInt64? = nil, isOlder: Bool = false,
        sentAfter: [String: UInt64] = [:], heldUpTo: UInt64? = nil, isGapClosing: Bool = false
    ) -> [String] {
        var snapshot = GoatBotChatSnapshot(botID: "b", chatID: "c", rows: page, hasMoreHistory: true, oldestSeq: start)
        snapshot.isWindow = true
        snapshot.newestSeq = newest
        snapshot.isGapClosing = isGapClosing
        return GoatBotFullViewModel.windowRows(
            held, taking: snapshot, isOlder: isOlder, turnRunning: true, baselineCounts: [:], sentAfter: sentAfter, heldUpTo: heldUpTo
        ).map(\.id)
    }

    /// Lines without a message can stand between two rows. Only a page that starts after the last line read leaves a hole.
    func testEarlierRowsStayOnlyWithoutAHole() {
        let old = row("old", "Old", seq: 2), waiting = row("local-1", .user, "ok", delivery: .waitingForConnection), new = row("a", "A", seq: 12)
        XCTAssertEqual(rows([old, waiting], [new], from: 10, heldUpTo: 9), ["old", "a", "local-1"])
        XCTAssertEqual(rows([old, waiting], [new], from: 10, heldUpTo: 8), ["a", "local-1"])
        XCTAssertEqual(
            rows([old, waiting], [new], from: 10, heldUpTo: 8, isGapClosing: true), ["old", "history-gap:old", "a", "local-1"], "the lines are on their way"
        )
    }

    /// Build 32: messages on both sides of a hole never stand side by side unmarked, and the mark goes with the hole.
    func testAHoleIsMarkedOnceUntilItCloses() {
        let old = row("old", "Old", seq: 2), new = row("a", "A", seq: 12), newer = row("b", "B", seq: 13), missing = row("m", "M", seq: 6)
        let marker = GoatBotChatRow.historyGap(after: old)
        XCTAssertEqual(rows([old, marker, new], [new, newer], from: 10, heldUpTo: 8, isGapClosing: true), ["old", marker.id, "a", "b"])
        XCTAssertEqual(rows([old, marker, new], [missing, new], from: 3, heldUpTo: 8), ["old", "m", "a"], "closed")
        XCTAssertEqual(rows([], [new], from: 10, isGapClosing: true), ["a"], "nothing above it")
        XCTAssertEqual(rows([old, marker, new], [new], from: 10, heldUpTo: 8), ["a"], "given up")
    }

    /// The phone can have several stretches with holes between them. Each hole keeps its mark while one is open.
    func testEveryHoleKeepsItsMark() {
        let first = row("first", "First", seq: 2), second = row("second", "Second", seq: 20), new = row("a", "A", seq: 40)
        let one = GoatBotChatRow.historyGap(after: first), two = GoatBotChatRow.historyGap(after: second)
        XCTAssertEqual(rows([first, one, second], [new], from: 38, isGapClosing: true), ["first", one.id, "second", two.id, "a"])
        XCTAssertEqual(rows([first, one, second, two, new], [new], from: 38, isGapClosing: true), ["first", one.id, "second", two.id, "a"])
        XCTAssertEqual(rows([first, one, second, two, new], [second, new], from: 15, isGapClosing: true), ["first", one.id, "second", "a"], "one closed")
        let third = row("third", "Third", seq: 21), again = row("second", "Second", seq: 41), mark = GoatBotChatRow.historyGap(after: third)
        XCTAssertEqual(
            rows([first, one, second, third], [new, again], from: 38, isGapClosing: true), ["first", one.id, "third", mark.id, "a", "second"],
            "the row after the hole moved into the page"
        )
    }

    /// The same words can be an older message. The one that waits must not vanish because of it.
    func testAnUnsentMessageIsNotTakenForAnOlderOne() {
        let waiting = row("local-1", .user, "ok", delivery: .waitingForConnection), reply = row("a", "Hi", seq: 100)
        let older = row("in-1", .user, "ok", seq: 5), newer = row("in-9", .user, "ok", seq: 101)
        XCTAssertEqual(rows([reply, waiting], [older, reply], from: 1, isOlder: true, sentAfter: ["local-1": 100]), ["in-1", "a", "local-1"])
        XCTAssertEqual(rows([reply, waiting], [older, reply, newer], from: 1, sentAfter: ["local-1": 100]), ["in-1", "a", "in-9"])
    }

    func testOnlyTheCopyOfTheSameReplyIsDropped() {
        let reply = row("item", "All done.", seq: 9, run: "r1")
        XCTAssertEqual(rows([reply], [row("n10", "All done.", seq: 10, run: "r1", isCopy: true)], from: 10), ["item"])
        XCTAssertEqual(rows([reply], [row("n10", "All done.", seq: 10, run: "r2", isCopy: true)], from: 10), ["item", "n10"], "another run")
        XCTAssertEqual(rows([reply], [row("n10", "All done.", seq: 10, run: "r1")], from: 10), ["item", "n10"], "not a copy")
        let twice = [row("n10", "All done.", seq: 10, run: "r1", isCopy: true), row("n11", "All done.", seq: 11, run: "r1", isCopy: true)]
        XCTAssertEqual(rows([reply], twice, from: 10), ["item", "n11"], "one copy for one message")
        let long = row("item", "I looked at it. All done.", seq: 9, run: "r1")
        XCTAssertEqual(rows([long], [row("n10", "All done.", seq: 10, run: "r1", isCopy: true)], from: 10), ["item"], "the copy can be the end")
    }

    /// A message can reach the phone while the older page is on its way.
    func testAnOlderPageKeepsTheOrderAndTheReplyBeingWritten() {
        let held = [row("b", "B", seq: 20), row("live", "Writing", isStreaming: true)]
        XCTAssertEqual(rows(held, [row("a", "A", seq: 10), row("b", "B", seq: 20), row("c", "C", seq: 30)], from: 10, isOlder: true), ["a", "b", "c", "live"])
        let ended = [row("b", "B", seq: 20), row("live", "Written.")]
        XCTAssertEqual(rows(ended, [row("a", "A", seq: 10), row("b", "B", seq: 20)], from: 10, isOlder: true), ["a", "b", "live"])
        XCTAssertEqual(rows(ended, [row("b", "B", seq: 20), row("item", "Written.", seq: 21)], from: 20, isOlder: true), ["b", "item"])
    }

    /// The computer took the message after it put the page together, so the page says nothing about it.
    func testAnOlderPageKeepsWhatCameAfterIt() {
        let reply = row("b", "B", seq: 20), page = [row("a", "A", seq: 10), reply]
        for delivery in [GoatBotDelivery.sent, .read(at: Date(timeIntervalSince1970: 0))] {
            let sent = row("local-1", .user, "Next", delivery: delivery), answer = row("answer", "Answer")
            XCTAssertEqual(
                rows([reply, sent, answer], page, from: 10, to: 20, isOlder: true, sentAfter: ["local-1": 20]), ["a", "b", "local-1", "answer"]
            )
            let echo = row("in-1", .user, "Next", seq: 21)
            XCTAssertEqual(rows([reply, sent], page + [echo], from: 10, to: 21, isOlder: true, sentAfter: ["local-1": 20]), ["a", "b", "in-1"])
            XCTAssertEqual(rows([reply, sent], page + [echo], from: 10, to: 21, sentAfter: ["local-1": 20]), ["a", "b", "in-1"])
        }
        let newer = row("c", "C", seq: 21), hidden = row("h", "H", seq: 19)
        XCTAssertEqual(rows([hidden, reply, newer], page, from: 10, to: 20, isOlder: true), ["a", "b", "c"], "a live page brought it first")
    }

    /// The computer cannot decode any line of its newest page.
    func testAPageWithoutAnyLineTakesNothingAway() {
        var page = GoatBotChatSnapshot(botID: "b", chatID: "c", rows: [], hasMoreHistory: true)
        page.isWindow = true
        let held = [row("a", "A", seq: 10)]
        let kept = GoatBotFullViewModel.windowRows(held, taking: page, isOlder: false, turnRunning: false, baselineCounts: [:], sentAfter: [:], heldUpTo: 10)
        XCTAssertEqual(kept.map(\.id), ["a"])
    }

    /// What a wider page explains, it replaces: a row it hides does not come back above the first message.
    func testAPageReplacesAllItCovers() {
        let held = [row("old", "Old", seq: 2), row("chatter", "By the way", seq: 21), row("b", "B", seq: 22)]
        XCTAssertEqual(rows(held, [row("a", "A", seq: 10), row("b", "B", seq: 22)], from: 10), ["old", "a", "b"])
    }

    private func project(_ lines: [[String: Any]], from start: UInt64? = nil) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: nil, window: ThreadParsedPage(lines: lines, hasMore: true, oldestSeq: start, newestSeq: nil, foldedTurns: nil),
            activeMarkdownOverride: nil, botID: "env::goat", chatID: "c", canOperate: true
        )
    }

    func testLinesOfAnOpenedTurnFarAboveAreLeftOut() {
        let lines = Build31BotHost.turn(1, from: 1, tools: 0) + Build31BotHost.turn(9, from: 400, tools: 0)
        let page = project(lines, from: 400)
        XCTAssertEqual(page.rows.map(\.text), ["Q9", "A9 is done."])
        XCTAssertEqual(page.oldestSeq, 400)
        XCTAssertEqual(page.rows.map(\.origin.seq), [400, 402])
    }

    func testAWorkerThatReportedIsNoLongerAtWork() {
        let launched: [String: Any] = ["seq": 1, "type": "thread.launched", "threadId": "thr_w", "title": "Work", "status": "running"]
        let reported: [String: Any] = ["seq": 2, "type": "child.reported", "childThreadId": "thr_w", "status": "completed", "summary": "Done"]
        XCTAssertEqual(project([launched]).activeWork.map(\.id), ["thr_w"])
        XCTAssertEqual(project([launched, reported]).activeWork, [])
    }

    /// Older computers use an item's id again in a later run.
    func testAnEarlierMessageWithTheSameIDDoesNotEndTheReply() {
        var reply = GoatBotLiveReply()
        func page(_ rows: [GoatBotChatRow]) -> GoatBotChatSnapshot { GoatBotChatSnapshot(botID: "b", chatID: "c", rows: rows, turnRunning: true) }
        _ = reply.merge(page([row("q", .user, "Q", seq: 90)]))
        _ = reply.receive(GoatBotReplyPiece(itemID: "item", offset: 0, text: "New words", isFinal: false), now: Date())
        guard case .snapshot(let merged)? = reply.merge(page([row("item", "Old words", seq: 3), row("q", .user, "Q", seq: 90)])).last else { return XCTFail("no page") }
        XCTAssertEqual(merged.rows.map(\.text), ["Old words", "Q", "New words"])
        XCTAssertEqual(Set(merged.rows.map(\.id)).count, 3)
        XCTAssertEqual(merged.rows.last?.isStreaming, true)
    }

    // MARK: - When the chat asks for older messages

    func testTheTopOfTheChatAsksForMore() {
        let tracker = GoatBotFeedScrollTracker(), now = Date()
        tracker.contentFits = false
        XCTAssertFalse(tracker.wantsOlderHistory(isDrag: true, isLoading: false, now: now), "far from the top")
        tracker.older.isNearTop = true
        XCTAssertFalse(tracker.wantsOlderHistory(isDrag: false, isLoading: false, now: now), "the chat follows its end")
        tracker.anchor.isFollowingBottom = false
        XCTAssertTrue(tracker.wantsOlderHistory(isDrag: false, isLoading: false, now: now))
        XCTAssertFalse(tracker.wantsOlderHistory(isDrag: false, isLoading: true, now: now))
        tracker.older.endedAt = now.addingTimeInterval(-0.1)
        XCTAssertFalse(tracker.wantsOlderHistory(isDrag: true, isLoading: false, now: now), "just loaded")
        tracker.older.endedAt = now.addingTimeInterval(-1)
        XCTAssertTrue(tracker.wantsOlderHistory(isDrag: false, isLoading: false, now: now), "again and again, not once")
        tracker.contentFits = true
        tracker.anchor.isFollowingBottom = true
        XCTAssertTrue(tracker.wantsOlderHistory(isDrag: true, isLoading: false, now: now), "a short chat asks when it is pulled")
    }

    func testAPageOfToolCallsIsReadPast() async throws {
        let host = Build31BotHost()
        host.addTurns(1...2)
        host.addTurns(3...3, tools: 1_500)
        host.addTurns(4...12)
        let model = Build31BotHost.model(try await host.connect())
        await model.loadChat(generation: model.generation)
        let first = try XCTUnwrap(model.rows.first?.id)
        for _ in 0..<4 where model.rows.first?.text != "Q1" { await model.loadOlderHistoryUntilRowsShow() }
        XCTAssertNotEqual(model.rows.first?.id, first)
        XCTAssertEqual(model.rows.map(\.text).prefix(4), ["Q1", "A1 is done.", "Q2", "A2 is done."])
        XCTAssertLessThanOrEqual(host.reads.count, 12, "larger pages while nothing shows")
        model.cancelAllTasks()
    }
}
