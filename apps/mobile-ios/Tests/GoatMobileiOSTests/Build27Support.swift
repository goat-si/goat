import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A live client connected to fake computers.
struct Build27LiveStack {
    let client: LiveGoatCoreClient
    let bridge: FakeNativeClientBridge
    let sockets: [String: String]

    static func make(_ environments: [String], scopes: [String] = ["terminal:read", "terminal:operate", "orchestration:operate"]) async throws -> Self {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(environments.map {
            PersistedPairedMachineRecord(
                environmentID: $0, nodeID: "node-\($0)", displayName: $0,
                remoteNoisePubB64: Data(repeating: 0x41, count: 32).base64EncodedString(),
                relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        for id in environments.dropFirst() { _ = try await client.reconnectMachine(id: id) }
        var sockets: [String: String] = [:]
        for opened in bridge.openedSockets { sockets[String(opened.nodeID.dropFirst("node-".count))] = opened.socketID }
        let stack = Self(client: client, bridge: bridge, sockets: sockets)
        for id in environments {
            stack.emit(id, [
                "type": "phone_hello", "environmentId": id, "nodeId": "node-\(id)", "label": id, "platform": "darwin", "scopes": scopes,
            ])
        }
        return stack
    }

    func emit(_ environment: String, _ root: [String: Any]) {
        bridge.emitInboundFrame(
            environmentID: environment, socketID: sockets[environment] ?? "", rawJSON: LiveGoatCoreClientProjections.encodeJSON(root)
        )
    }

    /// The languages of every key in the string catalog.
    static func catalog() throws -> [String: [String]] {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources/Localizable.xcstrings")
        let root = try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any]
        let strings = root?["strings"] as? [String: [String: Any]] ?? [:]
        return strings.mapValues { Array((($0["localizations"] as? [String: Any]) ?? [:]).keys) }
    }
}
