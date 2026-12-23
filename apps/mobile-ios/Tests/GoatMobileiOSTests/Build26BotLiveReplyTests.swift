import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 10: the parts behind a live bot chat, one at a time. Build26BotLiveChatTests has the whole path.
@MainActor
final class Build26BotLiveReplyTests: XCTestCase {
    // MARK: - The surface follows the chat (B1)

    func testTheSurfaceFollowsTheChatAndNeverFallsBackInBetween() async {
        let surface = SurfaceLog(), claims = ThreadFocusSurfaceClaims()
        let chat = GoatBotChatSurface(claims: claims)
        let one = GoatBotChatSurface.Target(machineID: "env-1", threadID: "a"), two = GoatBotChatSurface.Target(machineID: "env-2", threadID: "b")
        chat.show(one, on: surface)
        XCTAssertEqual(surface.log, [], "A chat that is not on screen takes nothing")
        chat.appear()
        chat.show(one, on: surface)
        chat.show(one, on: surface)
        XCTAssertEqual(surface.log, ["env-1/a"])
        // The app's client drops a claim made before it was ready, so the first page claims once more.
        chat.show(one, on: surface, isLoaded: true)
        chat.show(one, on: surface, isLoaded: true)
        XCTAssertEqual(surface.log, ["env-1/a", "env-1/a"])
        chat.show(two, on: surface)
        XCTAssertEqual(surface.log.suffix(1), ["env-2/b"], "Switching never passes the workspace, which would drop Rust's text")
        chat.disappear()
        chat.disappear()
        XCTAssertEqual(surface.log.suffix(2), ["env-2/b", "released"])
    }

    func testTheModelClaimsTheChatItShows() {
        let surface = SurfaceLog(), model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: surface))
        model.deferHomeLoad = true
        func bot(_ id: String, _ chats: [String]) -> GoatBotFullBot {
            GoatBotFullBot(
                id: id, name: id, machineName: "Home", isConnected: true, chats: chats.map { GoatBotChat(id: $0, title: $0) },
                chatTabsSupported: true, isMain: false, acceptsAttachments: true
            )
        }
        model.bots = [bot("env-1::goat", ["a", "a2"]), bot("env-2::helper", ["b"])]
        model.setOnScreen(true)
        model.open(botID: "env-1::goat")
        model.selectChat("a2")
        model.open(botID: "env-2::helper")
        XCTAssertEqual(surface.log, ["env-1/a", "env-1/a2", "env-2/b"])
        model.setOnScreen(false)
        XCTAssertEqual(surface.log.last, "released")
        model.cancelAllTasks()
    }

    func testTheSurfaceNamesTheOwnerAndTheInnerThread() {
        typealias Target = GoatBotChatSurface.Target
        XCTAssertEqual(GoatBotChatSurface.target(serviceBotID: "env-1::goat", chatID: "thr"), Target(machineID: "env-1", threadID: "thr"))
        XCTAssertEqual(GoatBotChatSurface.target(serviceBotID: "env-1::goat", chatID: "env-1::thr"), Target(machineID: "env-1", threadID: "thr"))
        XCTAssertEqual(
            GoatBotChatSurface.target(serviceBotID: "env-hub::goat", chatID: "goat2-remote:node-9:thr"), Target(machineID: "node-9", threadID: "thr")
        )
        XCTAssertNil(GoatBotChatSurface.target(serviceBotID: "goat", chatID: "thr"))
    }

    // MARK: - The text of a reply

    private func piece(_ text: String, at offset: Int, item: String = "m1", final: Bool = false) -> GoatBotReplyPiece {
        GoatBotReplyPiece(itemID: item, offset: offset, text: text, isFinal: final)
    }

    private func page(_ rows: [GoatBotChatRow] = [], running: Bool = true, hides: Bool = false) -> GoatBotChatSnapshot {
        GoatBotChatSnapshot(botID: "b", chatID: "c", rows: rows, turnRunning: running, hidesLiveReply: hides)
    }

    private func row(_ id: String, _ text: String, streaming: Bool = false) -> GoatBotChatRow {
        GoatBotChatRow(id: id, kind: .bot, text: text, createdAt: Date(timeIntervalSince1970: 0), isStreaming: streaming)
    }

    /// Applies events the way the chat does and fails on one that would make it load again.
    private func chat() -> GoatBotFullViewModel { GoatBotFullViewModel(service: ClientGoatBotFullService(calls: SurfaceLog())) }

    func testPiecesThatOverlapOrRepeatNeverDoubleTheText() {
        var reply = GoatBotLiveReply()
        let model = chat()
        for next in [piece("Hi 👋", at: 0), piece("👋 the", at: 3), piece("Hi", at: 0), piece("Hi 👋 there", at: 0), piece("there", at: 6), piece("!", at: 11)] {
            reply.receive(next, now: Date()).forEach(model.apply)
        }
        XCTAssertEqual(model.rows.map(\.text), ["Hi 👋 there!"])
        XCTAssertEqual(model.resyncCount, 0)
        reply.receive(piece("", at: 12, final: true), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.isStreaming), [false])
    }

    func testAPageReadDuringAReplyKeepsItsExactText() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.receive(piece("- one\n", at: 0), now: Date()).forEach(model.apply)
        reply.merge(page([row("old", "Before"), row("streaming-tail", "one", streaming: true)])).forEach(model.apply)
        reply.receive(piece("- two", at: 6), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before", "- one\n- two"])
        XCTAssertEqual(model.rows.map(\.id), ["old", "m1"])
        reply.merge(page([row("old", "Before"), row("m1", "- one\n- two\n- three")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before", "- one\n- two\n- three"], "The finished message takes its place")
        XCTAssertEqual(model.resyncCount, 0)
    }

    func testAMissingPieceWaitsForTheWholeText() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.receive(piece("One ", at: 0), now: Date()).forEach(model.apply)
        XCTAssertEqual(reply.receive(piece("three", at: 8), now: Date()), [])
        XCTAssertTrue(reply.isIncomplete)
        reply.merge(page()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["One "], "What was there stays")
        reply.receive(piece("One two three", at: 0), now: Date()).forEach(model.apply)
        XCTAssertFalse(reply.isIncomplete)
        XCTAssertEqual(model.rows.map(\.text), ["One two three"])
        XCTAssertEqual(model.resyncCount, 0)
    }

    /// Once the bot has given its answer, what the agent writes to close its turn is hidden on the page. It must not flash by.
    func testClosingWordsAfterTheAnswerStayHidden() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.receive(piece("Reported ", at: 0), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.count, 1)
        reply.merge(page([row("answer", "Here it is")], hides: true)).forEach(model.apply)
        reply.receive(piece("the result.", at: 9), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Here it is"])
        XCTAssertEqual(model.resyncCount, 0)
    }

    func testTheProjectionSaysWhenTheRunIsAnswered() {
        let lines = [
            #"{"seq":1,"type":"input.accepted","inputId":"i","at":"2026-12-23T03:00:00Z","startsRun":true,"from":{"kind":"user"},"text":"Hi"}"#,
            #"{"seq":2,"type":"run.started","runId":"r","inputIds":["i"],"at":"2026-12-23T03:00:01Z"}"#,
        ]
        let answer = #"{"seq":3,"type":"user.notified","runId":"r","kind":"result","source":"session","text":"Done","at":"2026-12-23T03:00:02Z"}"#
        func hides(_ lines: [String]) -> Bool {
            GoatBotPageProjection.project(
                pageJSON: #"{"lines":[\#(lines.joined(separator: ","))]}"#, activeMarkdownOverride: nil, botID: "b", chatID: "c", canOperate: true
            ).hidesLiveReply
        }
        XCTAssertFalse(hides(lines))
        XCTAssertTrue(hides(lines + [answer]))
    }

    func testASilentReplyNeverShows() {
        var reply = GoatBotLiveReply()
        let model = chat()
        for next in [piece("NO", at: 0), piece("_REPLY", at: 2)] { reply.receive(next, now: Date()).forEach(model.apply) }
        XCTAssertEqual(model.rows, [])
        reply.receive(piece("Not now", at: 0, item: "m2"), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Not now"])
    }

    /// A page read just before the run started says that nothing runs. The reply is back with its next piece.
    func testAnOlderPageDoesNotLoseTheReply() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.receive(piece("Good ", at: 0), now: Date()).forEach(model.apply)
        reply.merge(page([row("old", "Before")], running: false)).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before"])
        reply.receive(piece("morning", at: 5), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before", "Good morning"])
        XCTAssertTrue(model.turnRunning)
        XCTAssertEqual(model.resyncCount, 0)
    }

    /// The page was asked for before the reply ended, so it does not have it yet.
    func testAnOlderPageKeepsTheFinishedReply() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.receive(piece("All done", at: 0), now: Date()).forEach(model.apply)
        reply.receive(piece("", at: 8, final: true), now: Date()).forEach(model.apply)
        reply.merge(page([row("old", "Before"), row("streaming-tail", "All", streaming: true)])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before", "All done"])
        XCTAssertEqual(model.rows.last?.isStreaming, false)
        reply.receive(piece("Next", at: 0, item: "m2"), now: Date()).forEach(model.apply)
        reply.merge(page([row("old", "Before")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before", "All done", "Next"])
        // A page asked for after the end decides by itself.
        reply.pageAsked()
        reply.merge(page([row("old", "Before"), row("m1", "All done.")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["Before", "All done.", "Next"])
        XCTAssertEqual(model.resyncCount, 0)
    }

    /// The page is faster than the last pieces, which are still on their way through the phone.
    func testTheLastPiecesAfterTheFinishedMessageAddNothing() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.receive(piece("All ", at: 0), now: Date()).forEach(model.apply)
        reply.merge(page([row("m1", "All done")])).forEach(model.apply)
        XCTAssertEqual(reply.receive(piece("done", at: 4), now: Date()), [])
        XCTAssertFalse(reply.isIncomplete)
        XCTAssertEqual(reply.receive(piece("", at: 8, final: true), now: Date()), [])
        XCTAssertEqual(model.rows.map(\.text), ["All done"])
        reply.receive(piece("Next", at: 0, item: "m2"), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["All done", "Next"])
    }

    /// The page brought the message before any of its pieces came.
    func testAMessageThatThePageHadFirstShowsOnce() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.merge(page([row("m1", "All done")], running: false)).forEach(model.apply)
        XCTAssertEqual(reply.receive(piece("All ", at: 0), now: Date()), [])
        XCTAssertEqual(reply.receive(piece("done", at: 4), now: Date()), [])
        XCTAssertEqual(reply.receive(piece("", at: 8, final: true), now: Date()), [])
        XCTAssertEqual(model.rows.map(\.text), ["All done"])
        XCTAssertFalse(model.turnRunning)
    }

    func testTheSameWordsAsTheAnswerBeforeStay() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.merge(page([row("m1", "Done.")])).forEach(model.apply)
        reply.receive(piece("Done.", at: 0, item: "m2"), now: Date()).forEach(model.apply)
        reply.merge(page([row("m1", "Done.")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.id), ["m1", "m2"])
        reply.receive(piece("", at: 5, item: "m2", final: true), now: Date()).forEach(model.apply)
        reply.merge(page([row("m1", "Done.")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.id), ["m1", "m2"])
        // The same words in a new row are this reply under another id.
        reply.merge(page([row("m1", "Done."), row("user-notified:9", "Done.")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.id), ["m1", "user-notified:9"])
    }

    /// Older computers use an item id again in a later run. The earlier answer stays as it is.
    func testAReplyNeverOverwritesAFinishedMessage() {
        var reply = GoatBotLiveReply()
        let model = chat()
        reply.merge(page([row("m1", "First answer")])).forEach(model.apply)
        reply.receive(piece("Second", at: 0), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["First answer", "Second"])
        reply.merge(page([row("m1", "First answer")])).forEach(model.apply)
        reply.receive(piece(" answer", at: 6), now: Date()).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["First answer", "Second answer"])
        reply.receive(piece("", at: 13, final: true), now: Date()).forEach(model.apply)
        reply.merge(page([row("m1", "First answer")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["First answer", "Second answer"])
        reply.pageAsked()
        reply.merge(page([row("m1", "First answer"), row("m1:9", "Second answer")])).forEach(model.apply)
        XCTAssertEqual(model.rows.map(\.text), ["First answer", "Second answer"])
        XCTAssertEqual(model.resyncCount, 0)
    }

    func testAToolThatLeftThePageDoesNotComeBackAsTheNewestStep() {
        func tool(_ id: String, completed seq: UInt64?) -> LiveRunningToolItem {
            LiveRunningToolItem(
                itemID: id, runID: "r", startedAt: nil, order: 1, completedSeq: seq, item: ["id": id, "type": "command_execution", "command": id]
            )
        }
        let snapshot = GoatBotPageProjection.project(
            pageJSON: #"{"lines":[{"seq":50,"type":"run.started","runId":"r","at":"2026-12-23T03:00:00Z"}]}"#, activeMarkdownOverride: nil,
            botID: "b", chatID: "c", canOperate: true, runningItems: [tool("gone", completed: 20), tool("fresh", completed: 51), tool("open", completed: nil)]
        )
        guard case .steps(let line)? = snapshot.activityPlacement.trailing else { return XCTFail("No steps") }
        XCTAssertEqual(line.steps.map(\.id), ["fresh", "open"])
    }

    // MARK: - The card's run (B5)

    func testTheCardCountsOnlyWhileThePageDoesNotKnowBetter() {
        func entry(_ seq: Int, _ type: String = "item.completed", run: String? = nil) -> [String: Any] {
            var line: [String: Any] = ["seq": seq, "type": type]
            line["runId"] = run
            return line
        }
        let card = GoatBotCardRun(runID: "r2", appliedSeq: 200)
        XCTAssertEqual(card.openRunID(in: [entry(120), entry(200)]), "r2")
        XCTAssertEqual(card.openRunID(in: [entry(120), entry(204)]), "r2", "The page goes on where the card stops and has no end")
        XCTAssertNil(card.openRunID(in: [entry(120), entry(204, "run.finished", run: "r2")]))
        XCTAssertEqual(card.openRunID(in: [entry(120, "run.finished", run: "r1"), entry(200)]), "r2")
        XCTAssertNil(card.openRunID(in: [entry(250), entry(300)]), "The end may be in the lines between")
    }

    // MARK: - Reads (B2)

    func testAReadThatFailsIsTriedAgainAndAnEndedChatReadsNoMore() async {
        let reads = Build24Box(0), answers = Build24Box(false)
        // Ten minutes: only a change can end this wait.
        let reloads = GoatBotChatReloads(retryAfter: { _ in .seconds(600) }) { reads.value += 1; return answers.value }
        reloads.request(after: .zero)
        await settle { reads.value == 1 }
        answers.value = true
        await settle {
            if reads.value == 1 { reloads.request() }
            return reads.value > 1
        }
        XCTAssertGreaterThan(reads.value, 1)

        reloads.end()
        let before = reads.value, later = Build24Box(0)
        reloads.request(after: .zero)
        let other = GoatBotChatReloads { later.value += 1; return true }
        other.request(after: .milliseconds(20))
        await settle { later.value == 1 }
        XCTAssertEqual(reads.value, before)
    }

    private func settle(_ condition: () -> Bool) async {
        // discipline-allow: test-fixed-sleep polls for the condition, five seconds at most
        for _ in 0..<500 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }
}

/// A client that serves bot chats and remembers what took its surface.
private final class SurfaceLog: GoatBotClientCalls, ThreadFocusSurfaceClient, @unchecked Sendable {
    private let lock = NSLock()
    private var entries: [String] = []
    var log: [String] { lock.withLock { entries } }
    func focusThreadSurface(threadID: String, machineID: String?) { lock.withLock { entries.append("\(machineID ?? "-")/\(threadID)") } }
    func releaseThreadSurface() { lock.withLock { entries.append("released") } }
}
