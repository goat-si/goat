import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class SentAttachmentLoaderTests: XCTestCase {
    private func client(scopes: String) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env", nodeID: "node", displayName: "Host",
            remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env", socketID: socket,
            rawJSON: "{\"type\":\"phone_hello\",\"scopes\":\(scopes)}")
        return (client, bridge)
    }

    func testSentAttachmentFetchAndDeniedScope() async throws {
        let (client, bridge) = try await client(scopes: "[\"orchestration:operate\"]")
        let item = ThreadMessageAttachment(id: "a", kind: .image, name: "a.png", mimeType: "image/png", sizeBytes: 3)
        bridge.rpcResponder = { method, _ in
            guard method == "create_asset_url" else { return (true, "{}", nil) }
            return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/token/a.png","expiresAt":9999999999999}}"#, nil)
        }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, data: Data([1, 2, 3])) }
        let data = try await client.loadSentAttachment(thread: GoatThreadRef(environmentId: "env", threadId: "thread"), attachment: item)
        XCTAssertEqual(data, Data([1, 2, 3]))
        XCTAssertEqual(bridge.recordedPenHttpFetches.first?.path, "/api/assets/token/a.png")
        do {
            _ = try await client.loadSentAttachment(thread: GoatThreadRef(environmentId: "env", threadId: "other::thread"), attachment: item)
            XCTFail("expected scope mismatch")
        } catch { XCTAssertEqual(bridge.recordedPenHttpFetches.count, 1) }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 403, data: Data([1, 2, 3])) }
        do {
            _ = try await client.loadSentAttachment(thread: GoatThreadRef(environmentId: "env", threadId: "env::thread"), attachment: item)
            XCTFail("expected HTTP refusal")
        } catch { XCTAssertEqual(bridge.recordedPenHttpFetches.count, 2) }
        let (denied, deniedBridge) = try await self.client(scopes: "[]")
        do {
            _ = try await denied.loadSentAttachment(thread: GoatThreadRef(environmentId: "env", threadId: "thread"), attachment: item)
            XCTFail("expected denial")
        } catch { XCTAssertTrue(deniedBridge.recordedPenHttpFetches.isEmpty) }
    }

    func testRefusesForeignAndTraversalPaths() {
        XCTAssertTrue(LiveGoatCoreClient.isSentAttachmentAssetPath("/api/assets/token/a.png"))
        for path in ["https://example.com/api/assets/t/a", "/api/assets/t/../a", "/api/assets/t/a%2fb", "/api/assets/t/a?x=1"] {
            XCTAssertFalse(LiveGoatCoreClient.isSentAttachmentAssetPath(path))
        }
    }
}
