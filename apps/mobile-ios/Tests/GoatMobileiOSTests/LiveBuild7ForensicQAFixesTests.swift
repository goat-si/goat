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
        // It has an `id` and no `reqId`. A pong behind a replay of cards makes a working socket look dead.
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"client_pong","id":7,"clientTsMs":1,"hostTsMs":2}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"id":7,"clientTsMs":1,"hostTsMs":2,"type":"client_pong"}"#), .urgent)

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
        // Flush via `cards_caught_up` (Build 11 P0-1 coalesces catch-up through the 60ms workspace coalescer).
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-burst",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_caught_up", "subId": "sub-cards"])
        )
        if workspaceNotifs.count == 0 {
            let flushExpectation = XCTNSNotificationExpectation(name: .goatLiveWorkspaceDidChange)
            await fulfillment(of: [flushExpectation], timeout: 2.0)
        }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            client.workspaceNotifyQueue.async { cont.resume() }
        }

        XCTAssertLessThanOrEqual(
            workspaceNotifs.count,
            5,
            "300 rapid card_changed frames must coalesce into <=5 workspace notifications instead of 300 (got \(workspaceNotifs.count))"
        )
        XCTAssertGreaterThanOrEqual(
            workspaceNotifs.count,
            1,
            "cards_caught_up must ensure at least one coalesced workspace notification is posted"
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

    // MARK: - Bug #4: Pen-Safe Bot Hydration Avoids Local `list_bots {}` Starvation & Hydrates Active Host + Pool Hub

    func testBug4_EnqueueBotHydrationPrioritizesActiveMachineFirstBehindCap3Queue() async throws {
        // 6 paired hosts, activeMachineID is Host 6 (`jun's MacBook Pro`)!
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 6, activeIndex: 5)
        bridge.rpcResponder = { method, params in
            if method == "list_bots", params.contains("\"machine\"") {
                return (true, #"{"bots":[{"botId":"bot-pool-hub","name":"Pool Hub Bot","role":"main","purpose":"Hub"}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        for idx in 0..<6 {
            let envID = envIDs[idx]
            let sockID = "sock-bot-\(idx + 1)"
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: envID, socketID: sockID, state: "connected", detail: nil)],
                hasMore: false
            ))
            await client.waitForDrainIdle()
        }

        // Build 11 P1-1: remote Pen connect must NEVER spam LocalUiOnly `list_bots {}` (which starved Bots tab).
        let localListBots = bridge.recordedRPCs.filter { $0.method == "list_bots" && !$0.paramsJSON.contains("\"machine\"") }
        XCTAssertEqual(localListBots.count, 0, "Connect must never send LocalUiOnly list_bots {}")

        // Active host (Host 6) streams its local bot via `subscribe_cards` (`bot_changed` + `cards_caught_up`) without queue starvation.
        bridge.emitInboundFrame(
            environmentID: envIDs[5],
            socketID: "sock-bot-6",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "bot_changed",
                "bot": ["botId": "bot-active-6", "name": "Active Host Bot", "role": "main", "purpose": "Active"],
            ])
        )
        bridge.emitInboundFrame(
            environmentID: envIDs[5],
            socketID: "sock-bot-6",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_caught_up", "subId": "sub-6"])
        )
        let beforePool = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(beforePool.bots.contains(where: { $0.id == "bot-active-6" }))

        // Remote Pool Hub advertised in `host_status` hydrates via valid `list_bots { "machine": ... }`.
        bridge.emitInboundFrame(
            environmentID: envIDs[5],
            socketID: "sock-bot-6",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "host_status",
                "poolOwner": ["v": 1, "phase": "ready", "nodeId": "hub-remote-6", "generation": 1, "rosterRevision": 1],
                "poolMain": ["nodeId": "hub-remote-6", "botId": "bot-pool-hub"],
            ])
        )

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(
            snap.bots.contains(where: { $0.id == "bot-active-6" }),
            "Once a remote Pool Hub owns the bots, this host's retired local bot must not be offered"
        )
        XCTAssertTrue(snap.bots.contains(where: { $0.id == "bot-pool-hub" }))
        let remoteListBots = bridge.recordedRPCs.filter { $0.method == "list_bots" && $0.paramsJSON.contains("\"machine\"") }
        XCTAssertGreaterThanOrEqual(remoteListBots.count, 1)
    }

    // MARK: - C-Gate R1 Regressions: Stream Lifecycle Urgent Routing, Depth-1 JSON Classifier, SocketFenceTracker, Memory Unsubscribe, Shell Summary Invalidation

    func testCGateR1_ClassifierRoutesStreamLifecycleToUrgentAndRespectsDepth1JSON() {
        typealias Classifier = UniFFINativeClientBridge.InboundFrameLaneClassifier

        // 1. Live streaming & interactive lifecycle frames stay on `.urgent` alongside `thread_event`/`thread_reset`.
        for frameType in [
            "text_append",
            "thread_status",
            "run.started",
            "item.completed",
            "run.finished",
            "outbox_ack",
            "settings",
            "host_status",
            "phones",
            "terminal_output",
            "terminal_state",
            "preview_frame",
            "live_view_control_changed",
            "computer_use_state",
        ] {
            let json = #"{"type":"\#(frameType)","subId":"sub-1"}"#
            XCTAssertEqual(
                Classifier.classify(rawJSON: json),
                .urgent,
                "Expected \(frameType) to route to .urgent so it never splits from thread_event/thread_reset"
            )
        }

        // 2. Nested `"type":"ping"` before top-level `"type":"card_changed"` MUST NOT misclassify as `.ping` (and get dropped).
        let nestedPingInCard = #"{"card":{"id":"t1","meta":{"type":"ping"},"title":"Ping test"},"type":"card_changed"}"#
        XCTAssertEqual(Classifier.classify(rawJSON: nestedPingInCard), .bulk)

        // 3. Nested non-string `"type":42` before top-level `"type":"card_changed"` still resolves top-level `"type"`.
        let nestedNonStringType = #"{"card":{"id":"t1","meta":{"type":42},"excerpt":"mentions \"reqId\" inside text"},"type":"card_changed"}"#
        XCTAssertEqual(Classifier.classify(rawJSON: nestedNonStringType), .bulk)

        // 4. Payload > 1 KiB with top-level `"type"` past byte 1024 classifies accurately without truncation.
        let largePadding = String(repeating: "a", count: 1600)
        let largeCardAfter1K = #"{"card":{"id":"t-big","excerpt":"\#(largePadding) \"reqId\":\"fake\""},"type":"card_changed"}"#
        XCTAssertEqual(Classifier.classify(rawJSON: largeCardAfter1K), .bulk)

        let largeRpcAfter1K = #"{"payload":{"body":"\#(largePadding)"},"type":"command_result","reqId":"rpc-big"}"#
        XCTAssertEqual(Classifier.classify(rawJSON: largeRpcAfter1K), .urgent)

        let largeUnknownRpcAfter1K = #"{"payload":{"body":"\#(largePadding)"},"type":"future_rpc_reply","reqId":"rpc-future"}"#
        XCTAssertEqual(Classifier.classify(rawJSON: largeUnknownRpcAfter1K), .urgent)

        // 5. Multi-part `inbox` frame containing `"reqId"` inside decision text MUST stay `.bulk` so part ordering is preserved.
        let multiPartInboxWithReqIDText = #"{"type":"inbox","part":{"index":1,"total":2},"items":[{"id":"d1","title":"Check \"reqId\" handling"}]}"#
        XCTAssertEqual(Classifier.classify(rawJSON: multiPartInboxWithReqIDText), .bulk)
    }

    func testCGateR1_SocketFenceTrackerPreventsClosedResurrectionAndHandlesABAReuse() {
        var tracker = UniFFINativeClientBridge.SocketFenceTracker(maxTrackedClosedSockets: 4)

        // Open sock-A at epoch 1.
        tracker.recordOpen(environmentID: "env-1", socketID: "sock-A", epoch: 1, allowReopenFromClosed: true)
        XCTAssertFalse(tracker.isStale(environmentID: "env-1", socketID: "sock-A", epoch: 1))

        // Immediate close via closeManagedSocket (`environmentID: nil`) must fence sock-A immediately.
        tracker.markClosed(environmentID: nil, socketID: "sock-A")
        XCTAssertTrue(tracker.isStale(environmentID: "env-1", socketID: "sock-A", epoch: 1))

        // Delayed `drainChanges` delivering old open event (`allowReopenFromClosed: false`) must NOT resurrect sock-A.
        tracker.recordOpen(environmentID: "env-1", socketID: "sock-A", epoch: 1, allowReopenFromClosed: false)
        XCTAssertTrue(tracker.isStale(environmentID: "env-1", socketID: "sock-A", epoch: 1))

        // Open sock-B at epoch 2.
        tracker.recordOpen(environmentID: "env-1", socketID: "sock-B", epoch: 2, allowReopenFromClosed: true)
        XCTAssertFalse(tracker.isStale(environmentID: "env-1", socketID: "sock-B", epoch: 2))
        XCTAssertTrue(tracker.isStale(environmentID: "env-1", socketID: "sock-A", epoch: 1))

        // Close sock-B, then reopen sock-A at epoch 3 (A -> B -> A socket ID reuse).
        tracker.markClosed(environmentID: "env-1", socketID: "sock-B")
        tracker.recordOpen(environmentID: "env-1", socketID: "sock-A", epoch: 3, allowReopenFromClosed: true)
        XCTAssertFalse(tracker.closedSocketIDs.contains("sock-A"))
        XCTAssertFalse(tracker.closedSocketOrder.contains("sock-A"))
        XCTAssertFalse(tracker.isStale(environmentID: "env-1", socketID: "sock-A", epoch: 3))
        // Stale frames from epoch 1 of sock-A or epoch 2 of sock-B remain fenced!
        XCTAssertTrue(tracker.isStale(environmentID: "env-1", socketID: "sock-A", epoch: 1))
        XCTAssertTrue(tracker.isStale(environmentID: "env-1", socketID: "sock-B", epoch: 2))
    }

    func testCGateR1_MemorySnapshotPreservesStatusWithinGraceWindowAndUnsubscribes() async throws {
        let (client, bridge, envIDs) = try makeFleetClient(machineCount: 1)
        let envID = envIDs[0]
        await Self.connectHost(envID, socketID: "sock-mem-grace", label: "jun's MacBook Pro", client: client, bridge: bridge)

        bridge.rpcResponder = { method, _ in
            if method == "memory_list_files" {
                // Find the real `subscribe_memory` subId that was sent concurrently and reply with `memory_status`.
                let subId = bridge.rawFramesSent.compactMap { frame -> String? in
                    guard let obj = LiveGoatCoreClientProjections.parseJSONObject(frame.text),
                          (obj["type"] as? String) == "subscribe_memory",
                          let id = obj["subId"] as? String else { return nil }
                    return id
                }.last ?? "memory-missing"
                bridge.emitInboundFrame(
                    environmentID: envID,
                    socketID: "sock-mem-grace",
                    rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                        "type": "memory_status",
                        "subId": subId,
                        "status": [
                            "enabled": true,
                            "syncEnabled": true,
                            "deviceId": "dev-mac-studio",
                            "fileCount": 1,
                            "conflictCount": 0,
                            "tombstoneCount": 0,
                            "updatedAt": "2026-12-20T15:53:01Z",
                        ],
                    ])
                )
                return (
                    true,
                    #"{"memoryFiles":[{"path":"MEMORY.md","kind":"markdown","bytes":10,"revision":"r1","updatedAt":"2026-12-20T15:53:01Z","synced":true,"virtualMerged":false,"hasConflict":false}]}"#,
                    nil
                )
            }
            return (true, "{}", nil)
        }

        let snap = try await client.loadHostMemorySnapshot(environmentID: envID)
        XCTAssertTrue(snap.available)
        XCTAssertEqual(snap.files.map(\.path), ["MEMORY.md"])
        XCTAssertEqual(snap.status?.deviceId, "dev-mac-studio", "memory_status arriving during list/grace window must be preserved")
        XCTAssertTrue(
            bridge.rawFramesSent.contains { $0.text.contains(#""type":"unsubscribe""#) },
            "loadHostMemorySnapshot must send an unsubscribe frame for its temporary memory subscription"
        )
    }

    func testCGateR1_OfflineShellSummaryInvalidatesOnFleetDeltaAndCardsCaughtUp() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _, envIDs) = try makeFleetClient(machineCount: 3, bridge: bridge)
        bridge.failingConnectEnvironments = [envIDs[2]]
        await Self.connectHost(envIDs[0], socketID: "sock-inv-0", label: "Host 1", client: client, bridge: bridge)
        await Self.connectHost(envIDs[1], socketID: "sock-inv-1", label: "Host 2", client: client, bridge: bridge)
        client.lock.withLock { client.perfShellSummaryQueryCount = 0 }

        _ = try await client.loadWorkspaceSnapshot()
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(client.lock.withLock { client.perfShellSummaryQueryCount }, 1)

        // `cards_caught_up` must invalidate cached offline shell summary.
        bridge.emitInboundFrame(
            environmentID: envIDs[0],
            socketID: "sock-inv-0",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_caught_up", "subId": "sub-cards"])
        )
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(client.lock.withLock { client.perfShellSummaryQueryCount }, 2)

        // A `fleet_delta` that changes nothing keeps the cached summary.
        bridge.emitInboundFrame(
            environmentID: envIDs[0],
            socketID: "sock-inv-0",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "fleet_delta", "seq": 1, "updated": [], "removed": []])
        )
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(client.lock.withLock { client.perfShellSummaryQueryCount }, 2)

        // A `fleet_delta` that changes a machine must also invalidate cached offline shell summary.
        bridge.emitInboundFrame(
            environmentID: envIDs[0],
            socketID: "sock-inv-0",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet_delta",
                "seq": 2,
                "updated": [["machine": ["nodeId": "node-new", "name": "New Mac"], "state": "online", "enabled": true]],
            ])
        )
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(client.lock.withLock { client.perfShellSummaryQueryCount }, 3)
    }
}
