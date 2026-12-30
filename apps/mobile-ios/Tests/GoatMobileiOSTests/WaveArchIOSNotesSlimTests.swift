import Foundation
import os
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class WaveArchIOSNotesSlimTests: XCTestCase {

    // MARK: - 3. FilesAndTerminal Routing & Streaming Behavior

    func testParseRemoteThreadIDHandlesValidPercentEncodedAndMalformedInputs() {
        let valid = LiveGoatCoreClient.parseRemoteThreadID("goat2-remote:node%20a:thr-123")
        XCTAssertEqual(valid?.nodeID, "node a")
        XCTAssertEqual(valid?.rawThreadID, "thr-123")

        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("thr-local"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("goat2-remote:onlynode"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("goat2-remote::thr-1"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("goat2-remote:node:"))
    }

    func testCommitOpenedTerminalSessionPreservesWireThreadFilteringAcrossOpenAndScript() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-term",
                nodeID: "node-term",
                displayName: "Term Mac",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: [],
                direct: [],
                hostAddress: "",
                routeKindRaw: "tailscale_direct"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: "env-term",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": "env-term",
                "nodeId": "node-term",
                "label": "Term Mac",
                "platform": "darwin",
                "scopes": ["terminal:read", "terminal:operate"],
            ])
        )
        bridge.rpcResponder = { method, paramsJSON in
            XCTAssertEqual(method, "terminal_open")
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let tid = (params?["threadId"] as? String) ?? "thr-x"
            let termID = tid == "thr-a" ? "term-a" : "term-b"
            return (true, #"{"terminal":{"terminalId":"\#(termID)","threadId":"\#(tid)","cwd":"/repo","live":true,"cols":80,"rows":24}}"#, nil)
        }

        let snapA = try await client.openTerminal(
            environmentID: "env-term",
            threadID: "thr-a",
            terminalID: "term-a",
            cwd: "/repo",
            initialInput: nil
        )
        XCTAssertEqual(snapA.sessions.map(\.sessionID), ["term-a"])

        let snapB = try await client.openTerminal(
            environmentID: "env-term",
            threadID: "thr-b",
            terminalID: "term-b",
            cwd: "/repo",
            initialInput: nil
        )
        // openTerminal filters by wireThreadID, so thr-b snapshot only contains term-b.
        XCTAssertEqual(snapB.sessions.map(\.sessionID), ["term-b"])
        XCTAssertEqual(snapB.activeSessionID, "term-b")
    }
}
