import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class LockedIntBox: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: Int
    init(_ value: Int) { self.storage = value }
    func get() -> Int { lock.withLock { storage } }
    func increment() -> Int {
        lock.withLock {
            storage += 1
            return storage
        }
    }
    func decrementIfPositive() -> Bool {
        lock.withLock {
            guard storage > 0 else { return false }
            storage -= 1
            return true
        }
    }
}

final class M3IntiOSIssue6715Tests: XCTestCase {
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    private func makeSeededStore(envID: String = "env-mbp", nodeID: String = "node-mbp") -> NativePairedMachineStore {
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.group")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: nodeID,
                displayName: "Demo Mac",
                remoteNoisePubB64: "cmVtb3RlcHVi",
                relays: ["wss://relay.example/pen"],
                direct: [],
                hostAddress: "demo-mac.ts.net",
                routeKindRaw: "tailscale"
            )
        ])
        return store
    }

    /// Issue #6715 (1): Socket closes with 4404 three times in a row while host is offline,
    /// then succeeds on the 4th attempt. Must report `.offline` (never stuck `.connecting` / `Online 0 / Offline 0`)
    /// and MUST keep retrying past 3 failures until the host comes back.
    func testReconnectRetriesPastThree4404FailuresAndShowsOfflineWhileDown() async throws {
        let bridge = FakeNativeClientBridge()
        let remainingFails = LockedIntBox(3)
        let fourthAttemptConnected = expectation(description: "4th reconnect attempt opens after 3x 4404")
        bridge.openSocketHandler = { envID, request, _ in
            if remainingFails.decrementIfPositive() {
                return NativeChangeBatch(
                    changes: [
                        .socketStateChanged(
                            environmentID: envID,
                            socketID: request.socketID,
                            state: "disconnected",
                            detail: "closeCode=4404"
                        )
                    ],
                    hasMore: false
                )
            }
            fourthAttemptConnected.fulfill()
            return NativeChangeBatch(
                changes: [
                    .socketStateChanged(
                        environmentID: envID,
                        socketID: request.socketID,
                        state: "connected",
                        detail: nil
                    )
                ],
                hasMore: false
            )
        }

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeSeededStore(),
            reconnectBaseDelaySeconds: 0.02,
            reconnectMaxDelaySeconds: 0.08,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()

        // Immediately after first 4404 close (before timer fires), status must be `.offline`, not `.connecting`.
        let downSnapshot = client.buildWorkspaceSnapshot(shellCards: [])
        let machineWhileDown = try XCTUnwrap(downSnapshot.machines.first(where: { $0.id == "env-mbp" }))
        XCTAssertNotEqual(machineWhileDown.status, .connecting, "Machine must transition to .offline after 4404 close")

        await fulfillment(of: [fourthAttemptConnected], timeout: 3.0)
        await client.waitForDrainIdle()

        let recoveredSnapshot = client.buildWorkspaceSnapshot(shellCards: [])
        XCTAssertEqual(
            recoveredSnapshot.machines.first(where: { $0.id == "env-mbp" })?.status,
            .online,
            "Reconnect must continue past 3 consecutive 4404 closes and reconnect once host returns"
        )
        XCTAssertGreaterThanOrEqual(bridge.openedSockets.count, 4)
        XCTAssertFalse(client.hasPendingReconnectTimerForTesting)
    }

    /// Issue #6715 (1): Returning to foreground and network changes must retry offline machines at once
    /// without waiting for a long backoff timer.
    func testForegroundAndNetworkChangeTriggerImmediateReconnect() async throws {
        let bridge = FakeNativeClientBridge()
        let remainingFails = LockedIntBox(2)
        bridge.openSocketHandler = { envID, request, _ in
            if remainingFails.decrementIfPositive() {
                return NativeChangeBatch(
                    changes: [
                        .socketStateChanged(
                            environmentID: envID,
                            socketID: request.socketID,
                            state: "disconnected",
                            detail: "closeCode=4404"
                        )
                    ],
                    hasMore: false
                )
            }
            return NativeChangeBatch(
                changes: [
                    .socketStateChanged(
                        environmentID: envID,
                        socketID: request.socketID,
                        state: "connected",
                        detail: nil
                    )
                ],
                hasMore: false
            )
        }

        // Long backoff (30s) proves foreground & network change bypass waiting for the timer.
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeSeededStore(),
            reconnectBaseDelaySeconds: 30.0,
            reconnectMaxDelaySeconds: 30.0,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        XCTAssertEqual(bridge.openedSockets.count, 1)
        XCTAssertEqual(client.buildWorkspaceSnapshot(shellCards: []).machines.first?.status, .offline)

        // Foreground retry fires attempt #2 (fails with 4404 again -> stays offline).
        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        XCTAssertEqual(bridge.openedSockets.count, 2)
        // Calling loadWorkspaceSnapshot() while backoff is scheduled must NOT re-dial or flip back to .connecting!
        let snapAfter4404Refresh = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snapAfter4404Refresh.machines.first?.status, .offline)
        XCTAssertEqual(bridge.openedSockets.count, 2, "loadWorkspaceSnapshot() must not bypass scheduled 4404 backoff")
        XCTAssertTrue(client.hasPendingReconnectTimerForTesting, "loadWorkspaceSnapshot() must preserve backoff timer")

        // Network-change retry fires attempt #3 -> connects immediately!
        client.handleNetworkPathSatisfied()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        XCTAssertEqual(bridge.openedSockets.count, 3)
        XCTAssertEqual(client.buildWorkspaceSnapshot(shellCards: []).machines.first?.status, .online)
    }

    /// Issue #6715 (1): Revoked (4401) machine must show `.authExpired` and NOT spin auto-reconnects,
    /// even when `loadWorkspaceSnapshot()` runs in response to `.goatLiveWorkspaceDidChange`.
    func test4401RevokedCloseStopsAutoReconnectAndShowsAuthExpired() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.openSocketHandler = { envID, request, _ in
            NativeChangeBatch(
                changes: [
                    .socketStateChanged(
                        environmentID: envID,
                        socketID: request.socketID,
                        state: "disconnected",
                        detail: "closeCode=4401 refusalReason=unlisted"
                    )
                ],
                hasMore: false
            )
        }

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeSeededStore(),
            reconnectBaseDelaySeconds: 0.02,
            reconnectMaxDelaySeconds: 0.04,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()

        // Subsequent workspace refresh (mirroring GoatAppRootView's 120ms coalesced refresh) must NOT redial 4401!
        let refreshed = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()

        XCTAssertFalse(client.hasPendingReconnectTimerForTesting, "4401 revoked device must not schedule auto-reconnect")
        XCTAssertEqual(bridge.openedSockets.count, 1, "4401 revoked device must not redial on loadWorkspaceSnapshot()")
        XCTAssertEqual(refreshed.machines.first?.status, .authExpired)
    }

    /// Issue #6715 (2): On a reconnected epoch-2 socket:
    /// - Stale epoch-1 `thread_event` frames must be ignored (only epoch-2 emits).
    /// - Outbox dispatch generation resolves to epoch >= 2 (never stale hardcoded `1`), leaving no Pending bubble.
    /// - A finished turn in `read_page` must NEVER duplicate the reply or stay `isStreamingActive == true`
    ///   even if `activeMarkdownSnapshot` still retains the finished text or the card status lags.
    func testEpoch2StaleSocketEventsIgnoredOutboxClearedAndCompletedTurnNeverDuplicatesOrSticksWorking() async throws {
        XCTAssertEqual(
            UniFFINativeClientBridge.resolvedOutboxDispatchGeneration(
                environmentID: "env-mbp",
                activeSocketID: "pen-env-mbp-2",
                attachmentEpochsBySocket: ["pen-env-mbp-2": 2],
                latestEpochByEnv: ["env-mbp": 2]
            ),
            2,
            "Epoch-2 outbox dispatch must pass socketGeneration >= 2, never hardcoded 1"
        )
        XCTAssertEqual(
            UniFFINativeClientBridge.resolvedOutboxDispatchGeneration(
                environmentID: "env-mbp",
                activeSocketID: nil,
                attachmentEpochsBySocket: [:],
                latestEpochByEnv: ["env-mbp": 3]
            ),
            3
        )

        let bridge = FakeNativeClientBridge()
        let pageJSON = """
        {
          "lines": [
            {"seq": 1, "type": "run.started", "runId": "run-2", "at": "2026-12-19T10:00:00Z"},
            {"seq": 2, "type": "item.completed", "runId": "run-2", "at": "2026-12-19T10:00:00Z",
             "item": {"id": "u-2", "type": "user_message", "messageId": "inp-2", "text": "ping epoch 2"}},
            {"seq": 3, "type": "item.completed", "runId": "run-2", "at": "2026-12-19T10:00:01Z",
             "item": {"id": "a-2", "type": "assistant_message", "text": "Reply from epoch 2"}},
            {"seq": 4, "type": "run.finished", "runId": "run-2", "status": "completed", "at": "2026-12-19T10:00:01Z"}
          ]
        }
        """
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, pageJSON, nil)
            }
            if method == "send_input" {
                return (true, #"{"inputId":"inp-2"}"#, nil)
            }
            return (true, "{}", nil)
        }
        // Simulate Rust's StreamingMarkdownSession retaining the finished turn text until surface switch.
        bridge.markdownOverride = "Reply from epoch 2"

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeSeededStore(),
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        let epoch1Socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        // Force epoch 2 via reconnectMachine.
        _ = try await client.reconnectMachine(id: "env-mbp")
        await client.waitForDrainIdle()
        let epoch2Socket = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        XCTAssertNotEqual(epoch1Socket, epoch2Socket)

        // Send a message on epoch 2 and confirm no Pending outbox entry remains.
        _ = try await client.dispatchMessage(
            threadID: "env-mbp::thr-1",
            text: "ping epoch 2",
            attachments: [],
            configuration: nil,
            dispatchMode: .auto
        )
        XCTAssertTrue(
            try bridge.listOutbox(environmentID: "env-mbp", scopeID: "thr-1").isEmpty,
            "Confirmed send_input on epoch 2 must clear the outbox entry (no stuck Pending bubble)"
        )

        // Count `goatLiveThreadDidChange` notifications from stale epoch-1 vs live epoch-2.
        let threadChangeCount = LockedIntBox(0)
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveThreadDidChange,
            object: nil,
            queue: nil
        ) { _ in
            _ = threadChangeCount.increment()
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        let threadEvent = #"{"type":"thread_event","threadId":"thr-1","line":{"seq":3,"type":"item.completed"}}"#
        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: epoch1Socket, rawJSON: threadEvent)
        XCTAssertEqual(
            threadChangeCount.get(),
            0,
            "Stale epoch-1 socket frames must be ignored once epoch-2 socket is active"
        )
        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: epoch2Socket, rawJSON: threadEvent)
        XCTAssertEqual(
            threadChangeCount.get(),
            1,
            "Live epoch-2 thread_event must trigger exactly one thread change notification"
        )

        // Simulate stale card still reporting `working` after `run.finished` arrived in `read_page`.
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: epoch2Socket,
            rawJSON: #"{"type":"card_changed","card":{"threadId":"thr-1","title":"Epoch 2","status":"working","updatedAtMs":1700000000000}}"#
        )

        let detail = try await client.loadThreadDetail(threadID: "env-mbp::thr-1", machineID: "env-mbp")
        XCTAssertTrue(detail.outboxEntries.isEmpty, "Reopening/loading thread must show zero stuck Pending outbox entries")
        let assistantMessages = detail.messages.filter { $0.role == .assistant }
        XCTAssertEqual(
            assistantMessages.count,
            1,
            "Completed turn must render exactly 1 assistant message, never duplicated by finished activeMarkdown"
        )
        XCTAssertEqual(assistantMessages.first?.body, "Reply from epoch 2")
        XCTAssertFalse(
            detail.isStreamingActive,
            "Completed turn (`run.finished`) must not stick `isStreamingActive == true` (Working for 1m+)"
        )
    }

    /// Pass 13 L13-03 + Security: `GoatAppRootView` must not keep the legacy `.onOpenURL` Settings-card
    /// pairing fallback now that `#6695` + `#6705` route links through `navigator.open(url:)`, and iOS
    /// pairing logs must never emit the 6-digit verification code.
    func testL1303RootViewRemovesLegacyPairFallbackAndPairingLogsNeverEmitCode() throws {
        let rootViewPath = Self.mobileIOSRoot.appendingPathComponent("Sources/App/GoatAppRootView.swift")
        let rootViewSource = try String(contentsOf: rootViewPath, encoding: .utf8)
        XCTAssertFalse(
            rootViewSource.contains("normalizeNativePairLink"),
            "L13-03: legacy native pair fallback must be removed from GoatAppRootView.swift"
        )
        XCTAssertFalse(
            rootViewSource.contains("presentPairing(route:"),
            "L13-03: .onOpenURL must delegate solely to navigator.open(url:), not presentPairing(route:)"
        )

        for rel in [
            "Sources/Core/Transport/LiveGoatCoreClientPairing.swift",
            "Sources/Core/Transport/GoatCorePenPairingService.swift",
            "Sources/Core/FFI/UniFFINativeClientBridge.swift",
        ] {
            let source = try String(contentsOf: Self.mobileIOSRoot.appendingPathComponent(rel), encoding: .utf8)
            for line in source.components(separatedBy: .newlines) where line.contains("GoatCoreLog.") {
                XCTAssertFalse(
                    line.contains("sasCode") || line.contains("opened.code") || line.contains("verificationCode"),
                    "Security: pairing log line in \(rel) must never print verification code: \(line)"
                )
            }
        }
    }
}
