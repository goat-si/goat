import XCTest
@testable import GoatMobileiOSCore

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
