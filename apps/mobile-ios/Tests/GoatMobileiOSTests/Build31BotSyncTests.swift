import XCTest
@testable import GoatMobileiOSCore

/// Build 31: a bot chat that syncs by itself never shows a refusal, and comes back by itself.
@MainActor
final class Build31BotSyncTests: XCTestCase {
    private static let refusal = GoatCoreError.rpcFailure(message: Build31BotHost.refusal)

    private func waitUntil(_ what: String = "", _ condition: () async -> Bool) async {
        // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
        for _ in 0..<500 { if await condition() { return }; try? await Task.sleep(for: .milliseconds(10)) }
        XCTFail("timed out: \(what)")
    }

    private func said(_ model: GoatBotFullViewModel) -> String {
        var words = [model.banner, model.alert?.message]
        if case .failed(let message) = model.loadPhase { words.append(message) }
        return words.compactMap { $0 }.joined(separator: "|").lowercased()
    }

    /// Right after a connection the computer has not sent its bots yet.
    func testNothingAsksForTheBotListThePhoneMayNotRead() async throws {
        let host = Build31BotHost(), client = try await host.connect(knowsBots: false)
        let model = Build31BotHost.model(client)
        model.replaceRows([GoatBotChatRow(id: "r", kind: .bot, text: "Hello", createdAt: Date(timeIntervalSince1970: 0))])
        model.loadPhase = .idle
        await model.start()
        await model.refreshBotProfile()
        _ = try? await client.fetchRawBotProfiles(environmentID: "env-hub")
        XCTAssertEqual(host.refused, [])
        let listed = try await client.goatBotList()
        XCTAssertEqual(listed.count, 0, "a computer that still syncs is left out, it does not fail the list")
        XCTAssertFalse(said(model).contains("not allowed"), said(model))
        model.cancelAllTasks()
    }

    func testARefusedSyncShowsNoRefusal() async {
        let calls = Build31SyncCalls()
        await calls.set(list: .failure(Self.refusal), load: .failure(Self.refusal))
        let model = Build31BotHost.model(calls)
        model.recovery.delay = { _ in .seconds(600) }
        model.replaceRows([GoatBotChatRow(id: "r", kind: .bot, text: "Hello", createdAt: Date(timeIntervalSince1970: 0))])
        await model.start()
        await model.loadTask?.value
        XCTAssertNil(model.banner)
        XCTAssertEqual(model.rows.map(\.text), ["Hello"])
        for _ in 0..<4 { await model.loadChat(generation: model.generation) }
        XCTAssertFalse(said(model).contains("not allowed"), said(model))
        XCTAssertEqual(model.banner, BotL10n.notPermitted(GoatL10n.activeLocale), "a refusal that lasts is said in the app's words")
        model.cancelAllTasks()
    }

    func testTheChatStaysOpenWhileTheRosterSyncs() async {
        let calls = Build31SyncCalls()
        await calls.set(list: .success([]))
        calls.isSyncing.value = true
        let model = Build31BotHost.model(calls)
        model.composerText = "half a message"
        await model.start()
        await model.loadTask?.value
        XCTAssertEqual(model.chatID, Build31BotHost.chatID)
        XCTAssertEqual(model.rows.map(\.text), ["Hello"])
        XCTAssertEqual(model.loadPhase, .loaded)
        XCTAssertEqual(model.composerText, "half a message")
        model.cancelAllTasks()
    }

    /// The reader can look at another screen before the list of bots is there.
    func testTheRosterStillComesAfterAnotherScreen() async {
        let calls = Build31SyncCalls()
        await calls.set(list: .success([]))
        calls.isSyncing.value = true
        let model = Build31BotHost.model(calls)
        await model.start()
        await model.loadTask?.value
        model.cancelAllTasks()
        let listed = GoatBotFullBot(
            id: Build31BotHost.botID, name: "GOAT Bot", machineName: "Home", machineID: "env-home", isConnected: true,
            chats: [GoatBotChat(id: Build31BotHost.chatID, title: "GOAT Bot"), GoatBotChat(id: "side", title: "Side")], isMain: true
        )
        await calls.set(list: .success([listed]))
        model.resumeStreamingIfNeeded()
        await waitUntil("the roster is read") { model.chats.count == 2 }
        XCTAssertEqual(model.chats.map(\.id), [Build31BotHost.chatID, "side"])
        XCTAssertEqual(model.chatID, Build31BotHost.chatID)
        XCTAssertEqual(model.rows.map(\.text), ["Hello"])
        model.cancelAllTasks()
    }

    func testAFailedFirstListIsTriedAgainWhenTheWorkspaceChanges() async {
        let calls = Build31SyncCalls()
        await calls.set(list: .failure(GoatCoreError.environmentOffline(environmentID: "env-home")))
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: calls))
        await model.start()
        XCTAssertNil(model.bot)
        await calls.set(list: .success([Build31SyncCalls.bot]))
        await waitUntil("the list is read again") {
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            return model.bot != nil
        }
        await waitUntil("the chat loads") { model.rows.map(\.text) == ["Hello"] }
        XCTAssertNil(model.banner)
        model.cancelAllTasks()
    }

    /// A live page can move the chat far ahead while an older page is on its way.
    func testAnOlderPageThatComesLateKeepsTheWayUp() async {
        let calls = Build31SyncCalls(), model = Build31BotHost.model(calls)
        await model.loadChat(generation: model.generation)
        (model.hasMoreHistory, model.oldestSeq) = (true, 100)
        var late = GoatBotChatSnapshot(botID: "b", chatID: "c", rows: [], hasMoreHistory: true, oldestSeq: 9_900)
        late.isWindow = true
        calls.older.value = late
        await model.loadOlderHistory()
        XCTAssertTrue(model.hasOlderHistory)
        XCTAssertEqual(model.oldestSeq, 9_900)
        await model.loadOlderHistory()
        XCTAssertFalse(model.hasOlderHistory, "the same place again ends the search")
        model.cancelAllTasks()
    }

    /// A stream can end without an error, for example when the client behind it is replaced.
    func testAStreamThatEndsIsOpenedAgain() async {
        let calls = Build31SyncCalls(), model = Build31BotHost.model(calls)
        model.recovery.delay = { _ in .zero }
        await model.loadChat(generation: model.generation)
        await waitUntil("subscribed") { calls.streams.value == 1 }
        calls.live.value?.finish()
        await waitUntil("subscribed again") { calls.streams.value == 2 }
        XCTAssertNil(model.banner)
        model.cancelAllTasks()
    }

    /// Connections are closed in the background. The chat catches up and keeps what the person had.
    func testReturningToTheAppReadsTheChatAgain() async {
        let calls = Build31SyncCalls(), model = Build31BotHost.model(calls)
        model.recovery.delay = { _ in .seconds(600) }
        await model.loadChat(generation: model.generation)
        model.composerText = "half a message"
        model.noteScene(isBackground: false, isActive: false)
        model.noteScene(isBackground: false, isActive: true)
        let idle = await calls.loads
        XCTAssertEqual(idle, 1, "a glance at the notifications is no absence")

        let generation = model.generation
        await calls.set(load: .failure(GoatCoreError.environmentOffline(environmentID: "env-home")))
        model.noteScene(isBackground: true, isActive: false)
        model.noteScene(isBackground: false, isActive: true)
        await model.loadTask?.value
        XCTAssertNil(model.banner, "the connection is on its way")
        XCTAssertEqual(model.rows.map(\.text), ["Hello"])
        for _ in 0..<2 { await model.loadChat(generation: model.generation) }
        XCTAssertNotNil(model.banner, "it stays away")
        await calls.set(load: .success("Hello again"))
        await model.loadChat(generation: model.generation)
        XCTAssertNil(model.banner)
        XCTAssertEqual(model.rows.map(\.text), ["Hello again"])
        XCTAssertEqual(model.composerText, "half a message")
        XCTAssertEqual(model.chatID, Build31BotHost.chatID)
        XCTAssertEqual(model.generation, generation)
        model.cancelAllTasks()
    }

    /// The person did something, so they get an answer, in the app's words.
    func testARefusedActionIsSaidInTheAppsWords() {
        for error: any Error in [Self.refusal, LiveStructuredRPCError(reason: "not_authorized", message: "no")] {
            XCTAssertEqual(GoatBotFullViewModel.message(for: error), BotL10n.notPermitted(GoatL10n.activeLocale))
        }
        XCTAssertEqual(GoatBotFullViewModel.message(for: GoatBotServiceError.failed("disk full")), "disk full")
    }

    func testAPhoneThatMayNotChangeSettingsDoesNotAskForSkills() async throws {
        let host = Build31BotHost()
        host.addTurns(1...2)
        let client = try await host.connect(), model = Build31BotHost.model(client)
        await model.loadChat(generation: model.generation)
        try await Task.sleep(for: .milliseconds(50)) // discipline-allow: test-fixed-sleep nothing may be sent, so there is nothing to wait for
        XCTAssertFalse(host.sent("rescan_global_skills"))
        model.cancelAllTasks()
    }

    /// The connection was replaced while the chat was open. The new one has not said what happened meanwhile.
    func testANewConnectionReadsTheChatAgain() async throws {
        let host = Build31BotHost()
        host.addTurns(1...3)
        let client = try await host.connect(), model = Build31BotHost.model(client)
        await model.loadChat(generation: model.generation)
        host.addTurns(4...4)
        client.lock.withLock { client.socketIDByEnv["env-hub"] = "sock-new" }
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await waitUntil("the new turn arrives") { model.rows.last?.text == "A4 is done." }
        XCTAssertEqual(model.rows.count, 8)
        model.cancelAllTasks()
    }
}

/// The calls of an open chat, with answers the test sets.
actor Build31SyncCalls: GoatBotClientCalls {
    static let bot = GoatBotFullBot(
        id: Build31BotHost.botID, name: "GOAT Bot", machineName: "Home", machineID: "env-home", isConnected: true,
        chats: [GoatBotChat(id: Build31BotHost.chatID, title: "GOAT Bot")], isMain: true
    )
    private var list: Result<[GoatBotFullBot], GoatCoreError> = .success([bot])
    private var load: Result<String, GoatCoreError> = .success("Hello")
    private(set) var loads = 0
    nonisolated let isSyncing = Build24Box(false)
    nonisolated let streams = Build24Box(0)
    nonisolated let older = Build24Box<GoatBotChatSnapshot?>(nil)
    nonisolated let live = Build24Box<AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation?>(nil)

    func set(list: Result<[GoatBotFullBot], GoatCoreError>? = nil, load: Result<String, GoatCoreError>? = nil) {
        if let list { self.list = list }
        if let load { self.load = load }
    }

    func goatBotList() async throws -> [GoatBotFullBot] { try list.get() }
    nonisolated func goatBotIsSyncing(machineID: String?) -> Bool { isSyncing.value }
    func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        loads += 1
        let text = try load.get()
        return GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: [GoatBotChatRow(id: "r", kind: .bot, text: text, createdAt: Date(timeIntervalSince1970: 0))]
        )
    }

    func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot {
        try XCTUnwrap(older.value)
    }

    nonisolated func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        let (stream, continuation) = AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream()
        live.value = continuation
        streams.value += 1
        return stream
    }

    func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws {}
}
