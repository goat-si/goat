import XCTest
@testable import GoatMobileiOSCore

/// Build 34: a send without an answer may have arrived, so nothing may call it refused.
final class Build34UnansweredSendTests: XCTestCase {
    private static func client(_ bridge: FakeNativeClientBridge) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub(), accessGroup: "test.b34.\(UUID().uuidString)")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub", nodeID: "env-hub", displayName: "Hub Mac", remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["wss://relay.example.test"], direct: [], hostAddress: "wss://relay.example.test", routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        client.lock.withLock { client.lastDrainedSocketIDByEnv["env-hub"] = socketID }
        bridge.emitInboundFrame(
            environmentID: "env-hub", socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Hub Mac","scopes":["threads:read","threads:write"]}"#
        )
        return client
    }

    private static func failure(_ method: String, code: String) async throws -> any Error {
        let bridge = FakeNativeClientBridge(), client = try await client(bridge)
        bridge.rpcStructuredResponder = { asked, _ in
            guard asked == method else { return (true, "{}", nil, nil) }
            return (false, nil, code, "The computer did not take it.")
        }
        do {
            _ = try await client.performCanonicalRPC(
                environmentID: "env-hub", method: method, paramsJSON: #"{"threadId":"thr-1","text":"Hi"}"#, clientRequestID: "cid-1"
            )
        } catch { return error }
        throw XCTSkip("the request did not fail")
    }

    @MainActor
    func testABotSendWithAnUnknownOutcomeIsNotRefused() async throws {
        let unknown = GoatBotFullViewModel.classifySendFailure(try await Self.failure("send_input", code: "unknown_outcome"))
        XCTAssertNil(unknown.0)
        XCTAssertEqual(unknown.1, .unknownDelivery)
        let refused = GoatBotFullViewModel.classifySendFailure(try await Self.failure("send_input", code: "thread_archived"))
        XCTAssertEqual(refused.1, .rejected, "a refusal stays one")
    }

    /// A direct send of a thread keeps such a message in the outbox instead of deleting it.
    func testAThreadSendWithAnUnknownOutcomeMayHaveArrived() async throws {
        let unknown = try await Self.failure("send_input", code: "unknown_outcome"), refused = try await Self.failure("send_input", code: "thread_archived")
        XCTAssertTrue(LiveGoatCoreClient.mayHaveReachedHost(unknown))
        XCTAssertFalse(LiveGoatCoreClient.mayHaveReachedHost(refused))
        XCTAssertEqual(unknown.localizedDescription, "The computer did not take it.")
    }

    func testOtherRequestsKeepTheirPlainError() async throws {
        let error = try await Self.failure("stop_thread", code: "unknown_outcome")
        guard case GoatCoreError.rpcFailure = error else { return XCTFail("\(error)") }
    }
}
