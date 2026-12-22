import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: a chat with a bot that lives behind a Hub, over an outage (E2E-22).
extension Build24BotsTests {
    private static let transport = "env-hub"
    private static let home = "env-home"

    /// Answers `read_page`, failing the first `failures` times.
    private final class Pages: @unchecked Sendable {
        private let lock = NSLock()
        private var failures = 0
        private(set) var reads = 0
        func fail(_ count: Int) { lock.withLock { failures = count } }
        func answer() -> (ok: Bool, resultJSON: String?, error: String?) {
            lock.withLock {
                reads += 1
                if failures > 0 { failures -= 1; return (false, nil, "remote_unreachable") }
                return (true, #"{"lines":[{"seq":1,"type":"input.accepted","inputId":"in-1","at":"2026-12-22T12:00:00Z","from":{"kind":"user"},"text":"Hello"}]}"#, nil)
            }
        }
    }

    private func relayedClient(_ bridge: FakeNativeClientBridge, _ pages: Pages) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.transport, nodeID: "node-hub", displayName: "Hub",
                remoteNoisePubB64: Data(repeating: 0x24, count: 32).base64EncodedString(), relays: ["https://relay.example.test"], direct: [],
                hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        bridge.openSocketHandler = { environmentID, request, _ in
            NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)], hasMore: false
            )
        }
        bridge.rpcResponder = { method, _ in method == "read_page" ? pages.answer() : (true, "{}", nil) }
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, reconnectBaseDelaySeconds: 60, reconnectMaxDelaySeconds: 60, enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        let socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv[Self.transport] })
        bridge.emitInboundFrame(
            environmentID: Self.transport, socketID: socket,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-home","generation":"1","rosterRevision":"1","roster":{"main":"goat"}},"poolMain":{"nodeId":"env-home","botId":"goat"}}"#
        )
        await client.waitForDrainIdle()
        client.frames.botSettings.replaceRemoteHubBotProfiles(
            transportEnvironmentID: Self.transport, hubNodeID: Self.home,
            botObjects: [["botId": "goat", "name": "GOAT Bot", "role": "main", "sessionThreadId": "bot-chat"]]
        )
        return client
    }

    private func subscriptions(_ bridge: FakeNativeClientBridge) -> Int {
        bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" && ($0.paramsJSON ?? "").contains("bot-chat") }.count
    }

    /// The Hub gave up on the bot's computer, and the reload that follows fails too: the chat keeps asking.
    func testALiveChatBehindAHubKeepsReloadingUntilTheComputerAnswers() async throws {
        let bridge = FakeNativeClientBridge(), pages = Pages()
        let client = try await relayedClient(bridge, pages)
        _ = try await client.goatBotLoadChat(botID: "env-home::goat", chatID: "bot-chat")
        let back = expectation(description: "The chat is read again")
        let stream = client.goatBotChatEvents(botID: "env-home::goat", chatID: "bot-chat")
        let reader = Task {
            for try await event in stream { if case .snapshot(let snapshot) = event, !snapshot.rows.isEmpty { back.fulfill(); return } }
        }
        pages.fail(1)
        client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        bridge.emitInboundFrame(
            environmentID: Self.transport, socketID: try XCTUnwrap(client.lock.withLock { client.socketIDByEnv[Self.transport] }),
            rawJSON: #"{"type":"error","subId":"sub-bot","code":"remote_unreachable","message":"Home is offline or unreachable"}"#
        )
        await fulfillment(of: [back], timeout: 10)
        reader.cancel()
        XCTAssertEqual(pages.reads, 3)
        XCTAssertEqual(subscriptions(bridge), 2, "The reload subscribes again")
    }

    /// The phone's own connection to the Hub dropped: the new one subscribes to the relayed chat again.
    func testANewConnectionToTheHubSubscribesToTheBotChatAgain() async throws {
        let bridge = FakeNativeClientBridge(), pages = Pages()
        let client = try await relayedClient(bridge, pages)
        _ = try await client.goatBotLoadChat(botID: "env-home::goat", chatID: "bot-chat")
        XCTAssertEqual(subscriptions(bridge), 1)
        let socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv[Self.transport] })
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.transport, socketID: socket, state: "disconnected", detail: "closeCode=1006")], hasMore: false
        ))
        await client.waitForDrainIdle()
        await client.forceReconnectAndRefresh()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        XCTAssertEqual(subscriptions(bridge), 2)
    }
}
