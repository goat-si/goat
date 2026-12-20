import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first -> green forensic regression tests for CEO Real-iPhone Build 7 Live QA P0 bugs:
/// 1. Stale/slow-trickling threads (`Grok Bot 조작 테스트` 92 -> 97 -> 174 over 30s):
///    - Pen 2-thread Tokio worker starvation from synchronous frame processing & uncoalesced
///      `.goatLiveWorkspaceDidChange` / `.goatLiveThreadDidChange` posts on every `card_changed`.
///    - 20/21 online hosts (1 offline) triggering repeated synchronous `shellSummary()` SQLite reads.
///    - Fractional ISO-8601 timestamps (`2026-12-20T15:53:01.123456Z`) in Priority sort order.
/// 2. Thread detail stuck on `"Syncing conversation..."` (`read_page` RPC buried behind card flood).
/// 3. Library -> Memory (`memory_list_files` blocked 3s behind serial `subscribe_memory`, `NSNull`
///    `machine` field rejection, and timeout recovery) & Library -> Artifacts (`artifact_list`).
/// 4. Bots tab starvation (`enqueueBotHydration` FIFO queue starving `activeMachineID` behind cap-3).
final class LiveBuild7ForensicQAFixesTests: XCTestCase {
    private func makeFleetClient(
        machineCount: Int,
        activeIndex: Int = 0,
        bridge: FakeNativeClientBridge = FakeNativeClientBridge()
    ) throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, envIDs: [String]) {
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests.build7qa",
            displayName: "GOAT Build 7 QA Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests.build7qa",
            appGroupIdentifier: "group.si.goat.tests.build7qa",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        var records: [PersistedPairedMachineRecord] = []
        var envIDs: [String] = []
        for idx in 1...machineCount {
            let envID = "env-b7-host-\(idx)"
            envIDs.append(envID)
            let keyRef = "goat.native.phone.identity.\(envID)"
            _ = keychain.upsert(NativeKeychainWriteItem(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: keyRef,
                valueData: Data(phoneIdentity.noiseKeyB64.utf8),
                accessGroup: identity.keychainAccessGroup,
                accessibility: .whenUnlockedThisDeviceOnly
            ))
            records.append(PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-b7-\(idx)",
                displayName: idx == machineCount ? "jun's MacBook Pro" : "Host \(idx)",
                remoteNoisePubB64: "remote-pub-\(idx)",
                relays: ["https://relay.goat.test"],
                direct: ["192.168.1.\(idx):4040"],
                hostAddress: "192.168.1.\(idx):4040",
                routeKindRaw: ConnectionRouteKind.directLAN.rawValue,
                phoneKeyRef: keyRef
            ))
        }
        store.savePairedMachines(records)
        store.saveActiveMachineID(envIDs[min(activeIndex, envIDs.count - 1)])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: identity,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore(fileURL: nil)
        )
        client.botHydrationGraceNanoseconds = 5_000_000
        return (client, bridge, envIDs)
    }

    private static func connectHost(
        _ envID: String,
        socketID: String,
        label: String = "Host",
        capabilities: [String] = ["phone_alerts/1", goat2PhoneCapabilityHostMemory],
        scopes: [String] = ["orchestration:read", "orchestration:operate", "memory:read"],
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge
    ) async {
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": envID,
                "label": label,
                "phoneId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "hello": ["capabilities": capabilities],
                "scopes": scopes,
            ])
        )
    }

    // MARK: - Bug #1: Pen Tokio Offload & Priority Lane Separation (`InboundFrameLaneClassifier` + `InboundFrameDispatcher`)

    func testBug1_InboundFrameLaneClassifierRoutesRPCsAndThreadFramesToUrgentAndCardsToBulk() {
        typealias Classifier = UniFFINativeClientBridge.InboundFrameLaneClassifier
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"ping","at":"2026-12-20T15:53:01Z"}"#), .ping)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"page","reqId":"rpc-1","lines":[]}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"command_result","reqId":"rpc-2","ok":true,"value":{}}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"error","reqId":"rpc-3","code":"not_found","message":"missing"}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"phone_hello","environmentId":"env-1"}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"memory_status","subId":"memory-1","status":{}}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"thread_caught_up","threadId":"t1"}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"thread_event","threadId":"t1","line":{}}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"custom_future_rpc","reqId":"rpc-9"}"#), .urgent)

        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"card_changed","card":{"id":"t1"}}"#), .bulk)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"cards_changed","cards":[]}"#), .bulk)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"cards_reset","subId":"s1"}"#), .bulk)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"bot_changed","subId":"s1","bot":{"botId":"b1"}}"#), .bulk)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"cards_caught_up","subId":"s1"}"#), .bulk)
    }

    func testBug1_InboundFrameDispatcherUrgentBypassesBlockedCardFloodAndPreservesBulkOrder() async {
        let dispatcher = UniFFINativeClientBridge.InboundFrameDispatcher(labelPrefix: "si.goat.tests.b7.dispatcher")
        let bulkGate = DispatchSemaphore(value: 0)
        let bulkStarted = DispatchSemaphore(value: 0)
        let urgentDone = DispatchSemaphore(value: 0)
        let orderLock = NSLock()
        nonisolated(unsafe) var bulkSequence: [Int] = []

        // Block bulkQueue with a slow initial card_changed burst (simulating 500 card frames):
        dispatcher.enqueue(lane: .bulk) {
            bulkStarted.signal()
            bulkGate.wait()
            orderLock.withLock { bulkSequence.append(0) }
        }
        for idx in 1...20 {
            dispatcher.enqueue(lane: .bulk) {
                orderLock.withLock { bulkSequence.append(idx) }
            }
        }
        XCTAssertEqual(bulkStarted.wait(timeout: .now() + 2.0), .success)

        // While bulkQueue is completely blocked, an urgent RPC reply (`read_page` / `artifact_list` / `memory_list_files`)
        // MUST execute immediately without waiting for the card_changed backlog!
        let urgentStart = Date()
        dispatcher.enqueue(lane: .urgent) {
            urgentDone.signal()
        }
        XCTAssertEqual(
            urgentDone.wait(timeout: .now() + 1.0),
            .success,
            "Urgent RPC response must bypass blocked bulk card_changed backlog"
        )
        XCTAssertLessThan(Date().timeIntervalSince(urgentStart), 0.5)

        // Unblock bulkQueue and verify strict FIFO ordering (`cards_reset` -> `card_changed` -> `bot_changed` -> `cards_caught_up`).
        bulkGate.signal()
        await dispatcher.waitUntilIdle()
        let recorded = orderLock.withLock { bulkSequence }
        XCTAssertEqual(recorded, Array(0...20), "Bulk queue must preserve strict FIFO ordering")
    }

    // MARK: - Bug #1: Burst `card_changed` Coalescing & Unopened Thread Notification Suppression

    func testBug1_BurstCardChangedCoalescesWorkspaceNotificationsAndSkipsUnopenedThreadNotifications() async throws {
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 1)
        let envID = envIDs[0]
        await Self.connectHost(envID, socketID: "sock-burst", label: "jun's MacBook Pro", client: client, bridge: bridge)

        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            private var value = 0
            func inc() { lock.withLock { value += 1 } }
            var count: Int { lock.withLock { value } }
        }
        let workspaceNotifs = Counter()
        let threadNotifs = Counter()
        let wsObs = NotificationCenter.default.addObserver(forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil) { _ in
            workspaceNotifs.inc()
        }
        let thrObs = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: nil) { _ in
            threadNotifs.inc()
        }
        defer {
            NotificationCenter.default.removeObserver(wsObs)
            NotificationCenter.default.removeObserver(thrObs)
        }

        // Stream 300 initial `card_changed` frames rapidly (simulating multi-host connect burst):
        for i in 1...300 {
            let cardFrame = LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-burst-\(i)",
                    "title": "Thread \(i)",
                    "status": "idle",
                    "appliedSeq": 1,
                    "updatedAt": "2026-12-20T15:53:01.123456Z",
                ],
            ])
            bridge.emitInboundFrame(environmentID: envID, socketID: "sock-burst", rawJSON: cardFrame)
        }
        // Flush via `cards_caught_up` (must notify immediately on catch-up).
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-burst",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_caught_up", "subId": "sub-cards"])
        )

        XCTAssertLessThanOrEqual(
            workspaceNotifs.count,
            5,
            "300 rapid card_changed frames must coalesce into <=5 workspace notifications instead of 300 (got \(workspaceNotifs.count))"
        )
        XCTAssertGreaterThanOrEqual(
            workspaceNotifs.count,
            1,
            "cards_caught_up must ensure at least one workspace notification is posted"
        )
        XCTAssertEqual(
            threadNotifs.count,
            0,
            "Initial card_changed burst for 300 unopened threads must post 0 .goatLiveThreadDidChange notifications (got \(threadNotifs.count))"
        )
        // Also confirm an OPEN/FOCUSED thread STILL receives `.goatLiveThreadDidChange` on `card_changed`!
        let openThreadID = "thr-burst-42"
        client.surfaceLock.withLock {
            client.focusedThreadSurface = .thread(environmentID: envID, threadID: openThreadID)
        }
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-burst",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": openThreadID,
                    "title": "Focused Thread",
                    "status": "running",
                    "appliedSeq": 2,
                    "updatedAt": "2026-12-20T15:53:02.000000Z",
                ],
            ])
        )
        XCTAssertEqual(
            threadNotifs.count,
            1,
            "Focused/open thread must still receive .goatLiveThreadDidChange when its card advances"
        )
    }

    // MARK: - Bug #1: 20/21 Online Hosts (1 Offline) Must Cache `shellSummary()` Instead of Hammering SQLite

    func testBug1_PartialOfflineFleetCachesShellSummaryAcrossBurstRefreshes() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _, envIDs) = try makeFleetClient(machineCount: 4, bridge: bridge)
        // Keep Host 4 genuinely offline (exact 20/21 scenario where `anyPairedOffline == true`).
        bridge.failingConnectEnvironments = [envIDs[3]]
        for idx in 0..<3 {
            await Self.connectHost(envIDs[idx], socketID: "sock-s-\(idx)", label: "Host \(idx + 1)", client: client, bridge: bridge)
        }
        client.lock.withLock { client.perfShellSummaryQueryCount = 0 }

        // Simulate 10 rapid workspace refreshes during initial card trickle:
        for _ in 0..<10 {
            _ = try await client.loadWorkspaceSnapshot()
        }
        let summaryCalls = client.lock.withLock { client.perfShellSummaryQueryCount }
        XCTAssertEqual(
            summaryCalls,
            1,
            "Repeated workspace refreshes while 1 host is offline must cache shellSummary() instead of running SQLite queries on every refresh (got \(summaryCalls))"
        )
    }

    // MARK: - Bug #1: Fractional ISO-8601 Timestamps & Priority Sort Order

    func testBug1_FractionalISO8601TimestampsParseWithoutTruncationInPriorityOrder() {
        let frames = LiveGoatCoreClientFrames()
        let envID = "env-b7-ts"
        let olderCard: [String: Any] = [
            "id": "thr-older-frac",
            "title": "Older Thread",
            "status": "idle",
            "unread": true,
            "createdAt": "2026-12-20T15:53:01.100000Z",
            "latestUserAuthoredMessageAt": "2026-12-20T15:53:01.123456Z",
            "updatedAt": "2026-12-20T15:53:01.123456Z",
        ]
        let newerCard: [String: Any] = [
            "id": "thr-newer-frac",
            "title": "Newer Thread",
            "status": "idle",
            "unread": true,
            "createdAt": "2026-12-20T15:53:01.200000Z",
            "latestUserAuthoredMessageAt": "2026-12-20T15:53:01.876543Z",
            "updatedAt": "2026-12-20T15:53:01.876543Z",
        ]
        for card in [olderCard, newerCard] {
            frames.handleInboundFrame(
                environmentID: envID,
                socketID: "sock-ts",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "card_changed", "card": card]),
                machineNameLookup: { _ in "jun's MacBook Pro" }
            )
        }
        let threads = frames.liveThreads()
        XCTAssertEqual(threads.count, 2)
        XCTAssertNotNil(threads.first?.lastPromptAt)
        let layout = ThreadListPartition.build(ThreadListPartitionInput(threads: threads))
        XCTAssertEqual(
            layout.priorityThreadIDs.map { HostScopedThreadID.rawThreadID(from: $0) },
            ["thr-newer-frac", "thr-older-frac"],
            "Fractional microsecond ISO-8601 timestamps must parse accurately and sort newest prompt first"
        )
    }

    // MARK: - Bug #3: Memory `loadHostMemorySnapshot` Must Not Serially Stall Behind `subscribe_memory`, & Must Accept `machine: null`

    func testBug3_MemoryLoadDoesNotBlockListFilesBehindStalledSubscribeMemoryAndAcceptsNullMachine() async throws {
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 1)
        let envID = envIDs[0]
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-mem", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        // Include explicit `"machine": null` (NSNull) in phone_hello to prove LiveMemoryStore does not drop it.
        let helloWithNullMachine = #"{"type":"phone_hello","machine":null,"environmentId":"\#(envID)","label":"jun's MacBook Pro","phoneId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","hello":{"capabilities":["host_memory"]},"scopes":["orchestration:read","memory:read"]}"#
        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-mem", rawJSON: helloWithNullMachine)

        // Answer `memory_list_files` immediately while NEVER answering `subscribe_memory` (`memory_status`).
        // Before fix: `loadHostMemorySnapshot` blocks for 3s waiting on `firstMemoryStatus` before even sending `memory_list_files`!
        let listSentAt = NSLock()
        nonisolated(unsafe) var listRpcDispatchedElapsed: TimeInterval?
        let start = Date()
        bridge.rpcResponder = { method, _ in
            if method == "memory_list_files" {
                listSentAt.withLock { listRpcDispatchedElapsed = Date().timeIntervalSince(start) }
                return (
                    true,
                    #"{"memoryFiles":[{"path":"MEMORY.md","kind":"markdown","bytes":42,"revision":"rev-1","updatedAt":"2026-12-20T15:53:01.123456Z","synced":true,"virtualMerged":false,"hasConflict":false}]}"#,
                    nil
                )
            }
            return (true, "{}", nil)
        }

        let snap = try await client.loadHostMemorySnapshot(environmentID: envID)
        XCTAssertTrue(snap.available, "phone_hello with machine:null must still establish readable LiveMemorySession")
        XCTAssertEqual(snap.files.map(\.path), ["MEMORY.md"])
        let elapsed = listSentAt.withLock { listRpcDispatchedElapsed } ?? 99.0
        XCTAssertLessThan(
            elapsed,
            1.0,
            "memory_list_files must dispatch immediately in parallel instead of stalling 3s behind subscribe_memory (took \(elapsed)s)"
        )
    }

    // MARK: - Bug #2 & #3: `read_page`, `artifact_list`, and `memory_list_files` Round-Trip & Timeout Recovery

    @MainActor
    func testBug2And3_ReadPageArtifactListAndMemoryListFilesRoundTripCleanly() async throws {
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 1)
        let envID = envIDs[0]
        await Self.connectHost(envID, socketID: "sock-rpcs", label: "jun's MacBook Pro", client: client, bridge: bridge)

        bridge.rpcResponder = { method, _ in
            switch method {
            case "read_page":
                return (
                    true,
                    """
                    {
                      "type": "page",
                      "threadId": "thr-55",
                      "hasMore": false,
                      "lines": [
                        {"v": 1, "seq": 1, "at": "2026-12-20T15:53:00Z", "type": "input.accepted", "inputId": "m1", "from": {"kind": "user"}, "text": "hi"},
                        {"v": 1, "seq": 2, "at": "2026-12-20T15:53:01Z", "type": "item.completed", "item": {"type": "assistant_message", "id": "m2", "text": "done"}}
                      ]
                    }
                    """,
                    nil
                )
            case "artifact_list":
                return (
                    true,
                    #"{"artifactList":{"artifacts":[{"artifactId":"art-1","title":"Report","kind":"markdown","latestVersion":1,"latestVersionId":"ver-1","createdAtMs":1766245981000,"updatedAtMs":1766245981000,"starred":false}]}}"#,
                    nil
                )
            case "memory_list_files":
                return (
                    true,
                    #"{"memoryFiles":[{"path":"USER.md","kind":"markdown","bytes":128,"revision":"rev-2","updatedAt":"2026-12-20T15:53:01.123456Z","synced":true,"virtualMerged":false,"hasConflict":false}]}"#,
                    nil
                )
            default:
                return (true, "{}", nil)
            }
        }

        // 1. Thread detail (`read_page`) exits Syncing and renders messages.
        let threadVM = ThreadDetailViewModel(threadID: "\(envID)::thr-55", machineID: envID, client: client)
        await threadVM.load()
        XCTAssertTrue(threadVM.isDetailLoaded)
        XCTAssertEqual(threadVM.messages.map(\.body), ["hi", "done"])

        // 2. Artifacts browser (`artifact_list`) exits Loading artifacts... and renders records.
        let artifactsModel = ArtifactsBrowserModel(
            client: GoatLibraryClientResolver.resolveArtifacts(client),
            machineID: envID,
            machineLabel: "jun's MacBook Pro"
        )
        await artifactsModel.loadList(connected: true)
        if case .ready(let records, _) = artifactsModel.listState {
            XCTAssertEqual(records.map(\.artifactId), ["art-1"])
        } else {
            XCTFail("Expected artifacts .ready, got \(artifactsModel.listState)")
        }

        // 3. Host memory browser (`memory_list_files`) exits Loading host memory... and renders files.
        let memoryModel = HostMemoryBrowserModel(
            client: GoatLibraryClientResolver.resolve(client),
            machineID: envID,
            machineLabel: "jun's MacBook Pro"
        )
        await memoryModel.connectionChanged(connected: true, supported: true)
        if case .ready(let available, _, let files) = memoryModel.listState {
            XCTAssertTrue(available)
            XCTAssertEqual(files.map(\.path), ["USER.md"])
        } else {
            XCTFail("Expected host memory .ready, got \(memoryModel.listState)")
        }
    }

    func testBug2_SingleFlightReadRPCTimeoutNeverStandsForever() async throws {
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 1)
        let envID = envIDs[0]
        await Self.connectHost(envID, socketID: "sock-to", label: "jun's MacBook Pro", client: client, bridge: bridge)
        bridge.rpcResponder = nil // Never reply -> must hit timeout cleanly!

        do {
            _ = try await client.performCanonicalRPC(
                environmentID: envID,
                method: "read_page",
                paramsJSON: #"{"threadId":"thr-hang","before":100,"limit":50}"#,
                timeoutMs: 120
            )
            XCTFail("Expected read_page to time out cleanly")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("timed out"), "Unexpected error: \(error)")
        }
    }

    // MARK: - Bug #4: `enqueueBotHydration` Must Prioritize `activeMachineID` First Ahead of Queued Hosts

    func testBug4_EnqueueBotHydrationPrioritizesActiveMachineFirstBehindCap3Queue() async throws {
        // 6 paired hosts, activeMachineID is Host 6 (`jun's MacBook Pro`)!
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 6, activeIndex: 5)
        bridge.rpcResponder = nil // Hold RPCs in flight so we can observe exact dispatch order!
        for idx in 0..<6 {
            let envID = envIDs[idx]
            let sockID = "sock-bot-\(idx + 1)"
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: envID, socketID: sockID, state: "connected", detail: nil)],
                hasMore: false
            ))
            await client.waitForDrainIdle()
        }

        // Wait for the first 3 cap slots to be occupied by Host 1, 2, 3.
        let firstWaveDeadline = Date().addingTimeInterval(2.0)
        while bridge.recordedRPCs.filter({ $0.method == "list_bots" }).count < 3 && Date() < firstWaveDeadline {
            await Task.yield()
        }
        let firstWave = bridge.recordedRPCs.filter { $0.method == "list_bots" }
        XCTAssertEqual(firstWave.count, 3)

        // Resolve ONLY the first in-flight RPC (Host 1) so 1 slot opens up.
        // Host 6 (`activeMachineID`) MUST jump to the front of the queue ahead of Host 4 and Host 5!
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: firstWave[0].environmentID,
                requestID: "req-1",
                ok: true,
                resultJSON: #"{"bots":[]}"#,
                errorCode: nil,
                errorMessage: nil
            )],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        let fourthDeadline = Date().addingTimeInterval(2.0)
        while bridge.recordedRPCs.filter({ $0.method == "list_bots" }).count < 4 && Date() < fourthDeadline {
            await Task.yield()
        }
        let fourthRPC = bridge.recordedRPCs.filter { $0.method == "list_bots" }.dropFirst(3).first
        XCTAssertEqual(
            fourthRPC?.environmentID,
            envIDs[5],
            "activeMachineID (Host 6) MUST be prioritized ahead of Host 4 & Host 5 in botRefreshPendingQueue (got \(fourthRPC?.environmentID ?? "nil"))"
        )
    }
}
