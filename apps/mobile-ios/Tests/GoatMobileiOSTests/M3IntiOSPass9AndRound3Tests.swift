import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression suite covering iOS Audit Pass 9 (`L9-01`..`L9-10`), E2E Round 3 findings
/// (ISO timestamps, send `CancellationError`, resolved question summary, `usage_limit` drop),
/// orange status dot while online, R7-06 `shellSummary()` non-live counts, `#6650`/`#6659`/`#6660`,
/// and thread-list `providerID` / bot-hiding fields.
final class M3IntiOSPass9AndRound3Tests: XCTestCase {

    private static func buildSamplePenQrV2Base64URL() -> String {
        let expiresAt = UInt32(Date().timeIntervalSince1970) + 600
        let relay = "wss://158-180-76-7.sslip.io"
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: 0x51, count: 16))
        bytes.append(contentsOf: Array(repeating: 0x52, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x53, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(1)
        bytes.append(4)
        bytes.append(contentsOf: [100, 64, 1, 9])
        bytes.append(UInt8((47021 >> 8) & 0xFF))
        bytes.append(UInt8(47021 & 0xFF))
        return PairingLinkParser.encodeBase64URL(Data(bytes))
    }

    private static func makePairedClient(
        envID: String = "env-demo-mac",
        label: String = "Demo Mac"
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-ios\",\"environmentId\":\"\(envID)\",\"label\":\"\(label)\"}"
            )
        }
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        return (client, bridge, sock)
    }

    /// Round-3 E2E #2: `LiveRefreshCoalescer` NEVER cancels an in-flight `refreshSilently()` RPC
    /// when a burst of live thread events arrives, and runs exactly one coalesced follow-up pass.
    @MainActor
    func testLiveRefreshCoalescerDoesNotCancelInFlightRefresh() async {
        final class RefreshProbe: @unchecked Sendable {
            private let lock = NSLock()
            var startedCount = 0
            var cancelledCount = 0
            func recordStart() -> Int { lock.withLock { startedCount += 1; return startedCount } }
            func recordCancel() { lock.withLock { cancelledCount += 1 } }
        }
        let probe = RefreshProbe()
        let coalescer = LiveRefreshCoalescer()

        coalescer.schedule(debounceMs: 0) {
            let run = probe.recordStart()
            if run == 1 {
                // Burst 4 live notifications while the first refresh is mid-flight.
                for _ in 0..<4 {
                    coalescer.schedule(debounceMs: 0) {
                        _ = probe.recordStart()
                        if Task.isCancelled { probe.recordCancel() }
                    }
                }
                await Task.yield()
                await Task.yield()
                if Task.isCancelled { probe.recordCancel() }
            }
        }

        await coalescer.waitForIdle()
        XCTAssertEqual(probe.cancelledCount, 0, "In-flight refresh must NEVER be cancelled by trailing live events")
        XCTAssertEqual(probe.startedCount, 2, "Burst of trailing events must coalesce into exactly 1 follow-up refresh")
    }

    /// C4 P1 #1 + #2:
    /// - `user_message` keyed by `messageId` reconciles `ThreadDetailViewModel.sendDraft()` without duplicating at bottom.
    /// - Real host `input.changed { cancelled: true }` and `input.delivered { outcome: "refused" }` suppress accepted inputs.
    @MainActor
    func testSendDraftReconcilesMessageIdWhenItemIdDiffersAndSuppressesHostCancelledInputs() async throws {
        let (client, bridge, _) = try await Self.makePairedClient()
        let pageJSON = """
        {"lines":[
          {"v":1,"seq":1,"at":"2026-12-19T02:30:00Z","type":"input.accepted","inputId":"in-srv-1","text":"Reconcile me"},
          {"v":1,"seq":2,"at":"2026-12-19T02:30:01Z","type":"item.completed","runId":"r1","item":{"id":"u-distinct-99","messageId":"in-srv-1","type":"user_message","text":"Reconcile me"}},
          {"v":1,"seq":3,"at":"2026-12-19T02:30:02Z","type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Done."}},
          {"v":1,"seq":4,"at":"2026-12-19T02:30:03Z","type":"input.accepted","inputId":"in-cancelled","text":"Never show cancelled"},
          {"v":1,"seq":5,"at":"2026-12-19T02:30:03Z","type":"input.changed","inputId":"in-cancelled","cancelled":true},
          {"v":1,"seq":6,"at":"2026-12-19T02:30:04Z","type":"input.accepted","inputId":"in-refused","text":"Never show refused"},
          {"v":1,"seq":7,"at":"2026-12-19T02:30:04Z","type":"input.delivered","inputId":"in-refused","outcome":"refused"}
        ]}
        """
        final class PageGate: @unchecked Sendable {
            private let lock = NSLock()
            var sent = false
            func markSent() { lock.withLock { sent = true } }
            func isSent() -> Bool { lock.withLock { sent } }
        }
        let gate = PageGate()
        bridge.rpcResponder = { method, _ in
            if method == "send_input" {
                gate.markSent()
                return (true, #"{"inputId":"in-srv-1"}"#, nil)
            }
            if method == "read_page" {
                return (true, gate.isSent() ? pageJSON : #"{"lines":[]}"#, nil)
            }
            return (true, "{}", nil)
        }
        let vm = ThreadDetailViewModel(
            threadID: "env-demo-mac::thr-reconcile",
            machineID: "env-demo-mac",
            client: client
        )
        await vm.load()
        vm.draftText = "Reconcile me"
        await vm.sendDraft()
        XCTAssertNil(vm.sendErrorMessage, "sendDraft must succeed without error")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "send_input" }), "sendDraft must actually dispatch send_input")
        await vm.refreshSilently()

        let userBodies = vm.messages.filter { $0.role == .user }.map(\.body)
        XCTAssertEqual(userBodies, ["Reconcile me"], "sendDraft reconciliation must match messageId and suppress input.changed(cancelled) + input.delivered(refused)")
    }

    /// Regression for `-j 4` flaky bot-roster race: Build 11 P1-1 eliminates connect-triggered
    /// local `list_bots {}` RPCs so an early connect path can never race or clobber a newer live
    /// `subscribe_cards` bot roster.
    func testStaleConnectRefreshBotsCannotClobberNewerWorkspaceBotList() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-race","label":"Race Mac"}"#
            )
        }
        bridge.rpcResponder = nil
        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(Self.buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        XCTAssertEqual(
            bridge.recordedRPCs.filter { $0.method == "list_bots" }.count,
            0,
            "Connect must never send LocalUiOnly list_bots {} that could race live subscribe_cards bots"
        )

        let sock = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv["env-race"] })
        bridge.emitInboundFrame(
            environmentID: "env-race",
            socketID: sock,
            rawJSON: #"{"type":"bot_changed","bot":{"botId":"bot-fresh","name":"Fresh Bot","purpose":"Live","sessionThreadId":"thr-f"}}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-race",
            socketID: sock,
            rawJSON: #"{"type":"cards_caught_up","subId":"sc-fresh"}"#
        )

        let ws = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(ws.bots.map(\.id), ["bot-fresh"])
    }
}
