import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Focused red-first regression suite for iOS Build 12 Ko L10n & Core P1/P2 fixes:
/// 1. Korean L10n wiring in Navigation/**, Features/Threads/**, Features/Inbox/**, and Features/Bots/**
///    against existing keys in Resources/Localizable.xcstrings (without breaking English parity).
/// 2. Eliminate duplicate 2x `.goatLiveThreadDidChange` delta dispatch in `GoatAppRootView.swift`.
/// 3. Register `.threadMcpApp` destination & matcher in Navigation so deep links and navigation open cleanly.
/// 4. Preserve WebSocket close codes (`1000`, `1006`, `4404`, `4401`, etc.) across `UniFFINativeClientBridge+Mapping`
///    and `Core/Transport/*` instead of dropping non-4401 codes to `nil`.
/// 5. Eliminate redundant `encodeJSON(root)` calls in `LiveGoatCoreClientFrames+BotSettings.swift` by
///    threading `rawJSON` from `Core/RPC/LiveGoatCoreClientFrames+Ingestion.swift`.
final class Build12KoL10nCoreTests: XCTestCase {

    // MARK: - Task 4: Preserve WebSocket close codes across Mapping & Core/Transport

    func testTask4_ParseSocketCloseCodePreservesAllCodesAndAvoidsSubstringFalsePositives() {
        XCTAssertEqual(UniFFINativeClientBridge.formatCloseCodeDetail(1006), "closeCode=1006")
        XCTAssertEqual(UniFFINativeClientBridge.formatCloseCodeDetail(4401), "closeCode=4401")
        XCTAssertNil(UniFFINativeClientBridge.formatCloseCodeDetail(nil))

        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=1000"), 1000)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=1006"), 1006)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=4404"), 4404)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=4401"), 4401)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "1001"), 1001)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=1011 reason=server"), 1011)
        XCTAssertNil(UniFFINativeClientBridge.parseSocketCloseCode(from: "network-drop"))
        XCTAssertNil(UniFFINativeClientBridge.parseSocketCloseCode(from: nil))
        // Must NOT false-positive on "14401" containing "4401"!
        XCTAssertNotEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=14401"), 4401)
    }

    func testTask4_TransportPreservesNon4401WebSocketCloseCodeToRpcSessionCoordinator() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-cc-1",
                nodeID: "node-cc-1",
                displayName: "Close Code Mac",
                remoteNoisePubB64: Data(repeating: 7, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.9",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            reconnectBaseDelaySeconds: 30,
            reconnectMaxDelaySeconds: 60,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore.inMemory()
        )
        let sockID = "sock-cc-1"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Disconnect with RFC 6455 abnormal closure `closeCode=1006` (exact format emitted by UniFFINativeClientBridge+Mapping.swift:156).
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID, state: "disconnected", detail: "closeCode=1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        XCTAssertEqual(
            client.frames.rpcSession.lastCloseCodeForTesting(environmentID: "env-cc-1"),
            1006,
            "Transport must preserve closeCode=1006 instead of dropping it to nil via UInt16(\"closeCode=1006\")"
        )
        XCTAssertEqual(client.buildWorkspaceSnapshot(shellCards: []).machines.first?.status, .offline)

        // Disconnect with `closeCode=4404` also preserves 4404.
        let sockID2 = "sock-cc-2"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID2, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID2, state: "disconnected", detail: "closeCode=4404")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        XCTAssertEqual(client.frames.rpcSession.lastCloseCodeForTesting(environmentID: "env-cc-1"), 4404)

        // Stale socket close while a newer socket is active must NOT overwrite lastCloseCodeByEnv.
        let sockID3 = "sock-cc-3"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID3, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        client.frames.rpcSession.onSocketClosed(environmentID: "env-cc-1", socketID: "sock-stale-old", closeCode: 1001)
        XCTAssertEqual(
            client.frames.rpcSession.lastCloseCodeForTesting(environmentID: "env-cc-1"),
            4404,
            "Stale socket close while newer socket is active must not overwrite lastCloseCodeByEnv"
        )
    }
}
