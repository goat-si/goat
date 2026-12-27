import XCTest
@testable import GoatMobileiOSCore

/// Build 31: a bot chat reads back to its first message, says every message once, and keeps what was read.
@MainActor
final class Build31BotHistoryTests: XCTestCase {
    private func open(_ client: LiveGoatCoreClient) async -> GoatBotFullViewModel {
        // A refresh waits two seconds for the lines between the new page and the old ones, and then shows them with a gap. Here it
        // waits until they are there, however slow the Mac is. testAGapShowsUntilItsLinesCome covers the other way.
        client.threadOpens.timing.gapWait = .seconds(120)
        let model = Build31BotHost.model(client)
        model.loadPhase = .loading
        await model.loadChat(generation: model.generation)
        return model
    }

    private func readBack(_ model: GoatBotFullViewModel, pages: Int = 60) async {
        for _ in 0..<pages where model.hasOlderHistory && model.olderHistoryError == nil { await model.loadOlderHistory() }
    }

    /// The rest of the short first page is read by itself, and only that read shows so many messages. A refresh during it shares its
    /// answer.
    private func waitForTheRestOfTheFirstPage(_ model: GoatBotFullViewModel, rows: Int = 12) async {
        await waitUntilObserved("the rest of the first page", timeout: .seconds(120)) { model.rows.count >= rows }
    }

    private func texts(_ model: GoatBotFullViewModel) -> [String] { model.rows.map(\.text) }

    private func turns(_ numbers: ClosedRange<Int>) -> [String] { numbers.flatMap { ["Q\($0)", "A\($0) is done."] } }

    func testScrollingUpReachesTheFirstMessage() async throws {
        let host = Build31BotHost()
        host.addTurns(1...45)
        let model = await open(try await host.connect())
        XCTAssertTrue(model.hasOlderHistory)
        await readBack(model)
        XCTAssertEqual(texts(model), turns(1...45))
        XCTAssertNil(model.olderHistoryError)
        model.cancelAllTasks()
    }

    /// The rest of the short first page arrives by itself. The way up goes on from there.
    func testScrollingUpAfterTheRestOfTheFirstPageCame() async throws {
        let host = Build31BotHost()
        host.addTurns(1...45, tools: 3)
        let model = await open(try await host.connect())
        await waitForTheRestOfTheFirstPage(model, rows: 20)
        XCTAssertEqual(host.reads.compactMap { $0["limit"] as? Int }, [30, 100])
        for page in 1...4 where model.hasOlderHistory {
            let count = model.rows.count
            await model.loadOlderHistoryUntilRowsShow()
            XCTAssertGreaterThan(model.rows.count, count, "page \(page): \(host.reads.last ?? [:]) \(model.olderHistoryError ?? "")")
        }
        XCTAssertEqual(texts(model), turns(1...45))
        model.cancelAllTasks()
    }

    /// The saved messages come first when a chat opens again, and the computer's page has fewer of them.
    func testAChatOpenedAgainStillReadsBack() async throws {
        let host = Build31BotHost()
        host.addTurns(1...45)
        let client = try await host.connect()
        let first = await open(client)
        await waitForTheRestOfTheFirstPage(first)
        // The phone keeps the lines of every page it read while the chat was open.
        for number in 46...60 {
            host.addTurns(number...number)
            await first.refreshCurrentChat()
        }
        first.cancelAllTasks()
        let again = await open(client)
        XCTAssertTrue(again.hasOlderHistory, "the way up is still known")
        await readBack(again)
        XCTAssertEqual(texts(again), turns(1...60))
        again.cancelAllTasks()
    }

    /// The host writes a reply twice. Wherever a page ends, the chat says it once.
    func testAReplyAtAPageBoundaryIsShownOnce() async throws {
        for tools in 0...9 {
            let host = Build31BotHost()
            host.addTurns(1...20, tools: tools)
            let model = await open(try await host.connect())
            for _ in 0..<30 {
                XCTAssertEqual(Set(texts(model)).count, model.rows.count, "\(tools) tools: \(texts(model).prefix(4))")
                guard model.hasOlderHistory else { break }
                await model.loadOlderHistory()
            }
            XCTAssertEqual(texts(model), turns(1...20), "\(tools) tools")
            model.cancelAllTasks()
        }
    }

    /// A page that comes while a turn runs has only the newest lines.
    func testALivePageKeepsThePagesReadBefore() async throws {
        let host = Build31BotHost()
        host.addTurns(1...30)
        let model = await open(try await host.connect())
        await readBack(model)
        XCTAssertEqual(texts(model), turns(1...30))
        host.lines += Build31BotHost.turn(31, from: host.lines.count + 1, tools: 5, isFinished: false)
        for _ in 0..<3 {
            await model.refreshCurrentChat()
            XCTAssertEqual(texts(model), turns(1...30) + ["Q31"])
            XCTAssertFalse(model.hasOlderHistory, "the first message is on screen")
        }
        model.cancelAllTasks()
    }

    /// The phone was away while many turns ran.
    func testNothingIsMissingAfterALongTimeAway() async throws {
        for readsBack in [false, true] {
            let host = Build31BotHost()
            host.addTurns(1...12)
            let model = await open(try await host.connect())
            await waitForTheRestOfTheFirstPage(model)
            if readsBack { await readBack(model) }
            host.addTurns(13...50)
            await model.refreshCurrentChat()
            XCTAssertTrue(readsBack || model.hasOlderHistory, "the way up is known")
            assertUnbroken(model, upTo: 50)
            await readBack(model)
            XCTAssertEqual(texts(model), turns(1...50), "read back before: \(readsBack)")
            model.cancelAllTasks()
        }
    }

    /// On a slow link the lines between take longer than a refresh waits. The chat says that some are missing, and they come by themselves.
    func testAGapShowsUntilItsLinesCome() async throws {
        let host = Build31BotHost()
        host.addTurns(1...12)
        let client = try await host.connect()
        let model = await open(client)
        await waitForTheRestOfTheFirstPage(model)
        await readBack(model)
        client.threadOpens.timing.gapWait = .zero
        // The newest page is answered at once. The one after it has the lines between.
        let mayAnswer = DispatchSemaphore(value: 0)
        host.onNextPageTaken = { [weak host] in
            host?.onNextPageTaken = { _ = mayAnswer.wait(timeout: .now() + 120) }
        }
        host.addTurns(13...50)
        await model.refreshCurrentChat()
        func gaps() -> Int { model.rows.filter { $0.kind == .historyGap }.count }
        XCTAssertEqual(gaps(), 1, "the chat says that messages are missing")
        XCTAssertEqual(model.rows.last?.text, "A50 is done.", "the newest ones are there")
        mayAnswer.signal()
        await waitUntilObserved("the lines between come", timeout: .seconds(120)) { gaps() == 0 }
        XCTAssertEqual(texts(model), turns(1...50))
        model.cancelAllTasks()
    }

    /// Two refreshes share one request, and its answer was taken before the newest messages were written. Nothing else asks again.
    func testARefreshThatGetsAnOlderAnswerCatchesUpByItself() async throws {
        let host = Build31BotHost()
        host.addTurns(1...12)
        let client = try await host.connect()
        let model = await open(client)
        await waitForTheRestOfTheFirstPage(model)
        let taken = expectation(description: "the page was taken"), mayAnswer = DispatchSemaphore(value: 0)
        host.onNextPageTaken = {
            taken.fulfill()
            _ = mayAnswer.wait(timeout: .now() + 20)
        }
        let earlier = Task { await model.refreshCurrentChat() }
        await fulfillment(of: [taken], timeout: 10)
        let reads = host.reads.count
        host.addTurns(13...50)
        let later = Task { await model.refreshCurrentChat() }
        func isShared() -> Bool { client.lock.withLock { client.inFlightReadRPCs.values.contains { !$0.waiters.isEmpty } } }
        // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
        for _ in 0..<1_000 where !isShared() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(isShared(), "the second refresh waits for the answer of the first")
        XCTAssertEqual(host.reads.count, reads, "it sent no request of its own")
        mayAnswer.signal()
        await earlier.value
        await later.value
        await waitUntilObserved("the chat catches up", timeout: .seconds(120)) { model.rows.last?.text == "A50 is done." }
        XCTAssertGreaterThan(host.reads.count, reads, "the chat read once more by itself")
        assertUnbroken(model, upTo: 50)
        await readBack(model)
        XCTAssertEqual(texts(model), turns(1...50))
        model.cancelAllTasks()
    }

    /// The messages from the first one on screen to the newest, without a hole the reader cannot see.
    private func assertUnbroken(_ model: GoatBotFullViewModel, upTo last: Int, line: UInt = #line) {
        XCTAssertEqual(texts(model), Array(turns(1...last).suffix(model.rows.count)), line: line)
    }

    /// So much was written that the lines between are not all read at once.
    func testAVeryLongAbsenceLeavesNoHole() async throws {
        let host = Build31BotHost()
        host.addTurns(1...12)
        let model = await open(try await host.connect())
        await waitForTheRestOfTheFirstPage(model)
        await readBack(model)
        host.addTurns(13...220)
        await model.refreshCurrentChat()
        assertUnbroken(model, upTo: 220)
        XCTAssertTrue(model.hasOlderHistory)
        await readBack(model)
        XCTAssertEqual(texts(model), turns(1...220))
        model.cancelAllTasks()
    }

    /// The saved messages end long before the computer's page starts.
    func testAChatOpenedAfterALongTimeHasNoHole() async throws {
        let host = Build31BotHost()
        host.addTurns(1...12)
        let client = try await host.connect()
        let first = await open(client)
        first.cancelAllTasks()
        host.addTurns(13...50)
        let again = await open(client)
        assertUnbroken(again, upTo: 50)
        await readBack(again)
        XCTAssertEqual(texts(again), turns(1...50))
        again.cancelAllTasks()
    }

    func testMoreThanFourHundredMessagesStay() async throws {
        let host = Build31BotHost()
        host.addTurns(1...260, tools: 0)
        let client = try await host.connect()
        let model = await open(client)
        await readBack(model)
        XCTAssertEqual(model.rows.count, 520)
        XCTAssertEqual(model.rows.first?.text, "Q1")
        model.cancelAllTasks()

        let again = await open(client)
        XCTAssertTrue(again.rows.count == 520 || again.hasOlderHistory, "the first messages can still be reached")
        assertUnbroken(again, upTo: 260)
        await readBack(again)
        XCTAssertEqual(texts(again), turns(1...260))
        again.cancelAllTasks()
    }
}
