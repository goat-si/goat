import XCTest
@testable import GoatMobileiOSCore

/// What a bot's face says, from the cards and computers the app gets to the request its row makes.
@MainActor
final class BotFaceFactsTests: XCTestCase {
    private let env = "env-studio"

    private func makeClient() -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: env, nodeID: "node-studio", displayName: "Studio",
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(), relays: ["https://relay.example"], direct: [],
                hostAddress: "100.64.0.99", routeKindRaw: "pen_relay"
            ),
        ])
        return LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(), identity: .preview, machineStore: store, enableNetworkMonitor: false, hotShellStore: .inMemory()
        )
    }

    private func bot(_ client: LiveGoatCoreClient) throws -> BotRosterItem {
        try XCTUnwrap(client.buildWorkspaceSnapshot(shellCards: [], allowSyncShellSummaryFFI: false).bots.first)
    }

    private func state(_ bot: BotRosterItem) -> BotFaceMotionRequest? {
        .init(bot, status: .resolve(bot, isMain: false, now: Date(), machineNamesByID: [:]))
    }

    // MARK: - A computer that is being reached

    private var saved: NativeHotShellSnapshot {
        NativeHotShellSnapshot(
            schemaVersion: NativeHotShellSnapshot.schemaVersion, savedAtMs: 1, activeMachineID: env,
            machines: [.init(id: env, name: "Studio", routeKind: "penRelay", hostAddress: nil, waiting: 0, running: 0)], cards: [],
            bots: [.init(
                id: "bot", environmentID: env, name: "Bot", roleSummary: "", activeThreadID: nil, unreadCount: 0, needsYou: false,
                isOwnedAgent: true, latestAnswerExcerpt: nil
            )],
            inboxCounts: .init(needsYou: 0, unread: 0)
        )
    }

    func testSavedBotsSayThatTheirComputerIsBeingReachedAndStopWhenItIsNot() throws {
        let client = makeClient()
        client.lock.withLock {
            client.cachedHotShellSnapshot = saved
            client.connectionStatusByEnv[env] = .connecting
        }
        XCTAssertEqual(state(try bot(client))?.facts?.isConnecting, true)
        client.lock.withLock { client.connectionStatusByEnv[env] = .offline }
        XCTAssertNil(state(try bot(client)), "The bot of a computer that is away has a still face")
    }

    func testTheFirstPictureOfTheAppIsBotsOfComputersBeingReached() {
        XCTAssertEqual(saved.toColdWorkspaceSnapshot()?.bots.map(\.faceFacts?.isConnecting), [true])
    }

    // MARK: - Cards

    private func connected(_ cards: [[String: Any]]) -> LiveGoatCoreClient {
        let client = makeClient()
        client.lock.withLock {
            client.socketIDByEnv[env] = "socket"
            client.connectionStatusByEnv[env] = .online
            client.cachedBotsRawJSONByEnv[env] = #"{"bots":[{"botId":"bot","name":"Bot","sessionThreadId":"session"}]}"#
        }
        send(cards, to: client)
        return client
    }

    private func send(_ cards: [[String: Any]], to client: LiveGoatCoreClient) {
        _ = client.frames.upsertCards(cards, environmentID: env, machineNameLookup: { _ in "Studio" })
    }

    private let session: [String: Any] = [
        "id": "session", "title": "Bot", "status": "idle", "latestAnswerExcerpt": "Done", "createdAt": "2026-12-23T09:00:00Z",
        "updatedAt": "2026-12-23T10:00:00Z",
    ]

    private func worker(_ id: String, _ status: String, answered: Bool = false) -> [String: Any] {
        [
            "id": id, "title": id, "status": status, "launchedBy": ["kind": "agent", "threadId": "session"],
            "latestAnswerExcerpt": answered ? "Done" : "", "createdAt": "2026-12-23T09:00:00Z", "updatedAt": "2026-12-23T11:00:00Z",
        ]
    }

    func testAnOldCardFromAHubDoesNotKeepABotWorking() throws {
        let client = connected([session, worker("a", "idle", answered: true)])
        var old = worker("a", "running")
        old["machine"] = ["nodeId": env, "name": "Studio"]
        _ = client.frames.upsertCards([old], environmentID: "env-hub", machineNameLookup: { _ in "Hub" })
        let work = try bot(client).faceFacts?.work
        XCTAssertEqual(work?.isActive, false)
        XCTAssertEqual(work?.ended?.didFail, false)
    }

    func testABotsFaceKnowsItsConversationAndItsWorkers() throws {
        let client = connected([session])
        XCTAssertEqual(try bot(client).faceFacts?.conversation?.status, "completed")
        XCTAssertNil(try bot(client).faceFacts?.work)
        send([worker("a", "running")], to: client)
        XCTAssertEqual(try bot(client).faceFacts?.work?.isActive, true)
        send([worker("a", "failed")], to: client)
        XCTAssertEqual(try bot(client).faceFacts?.work?.isActive, false)
        XCTAssertEqual(try bot(client).faceFacts?.work?.ended?.didFail, true)
    }

    func testOneMoreWorkerDoesNotRedrawTheBot() throws {
        let client = connected([session, worker("a", "running")])
        let before = try bot(client).faceFacts
        send([worker("b", "running"), worker("c", "running")], to: client)
        XCTAssertNotNil(before)
        XCTAssertEqual(try bot(client).faceFacts, before)
    }

    func testOfTwoWorkersThatEndTogetherTheFailedOneCounts() {
        func ended(_ status: String) -> BotFaceFacts.Conversation {
            .init(card: ["status": status, "latestAnswerExcerpt": "Done"], createdAt: 1, userMessageAt: nil, completedAt: 7, updatedAt: 7)
        }
        XCTAssertEqual(BotFaceFacts.Work([ended("failed"), ended("idle")])?.ended?.didFail, true)
        XCTAssertEqual(BotFaceFacts.Work([ended("idle"), ended("failed")])?.ended?.didFail, true)
    }

    func testABotOfAnotherComputersHubSaysWhatItsCardSays() {
        let failed = BotFaceFacts.Conversation(card: ["status": "failed"], createdAt: 1, userMessageAt: nil, completedAt: 7, updatedAt: 7)
        let bots = LiveGoatCoreClientProjections.projectBots(
            parsed: LiveGoatCoreClientProjections.parseBotProfiles(json: #"{"bots":[{"botId":"bot","name":"Bot","sessionThreadId":"session"}]}"#),
            environmentID: "hub", facesByRawID: ["session": failed]
        )
        XCTAssertEqual(bots.first?.faceFacts?.conversation?.hasFailed, true)
    }
}
