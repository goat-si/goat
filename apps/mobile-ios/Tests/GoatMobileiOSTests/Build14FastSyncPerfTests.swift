import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression & performance suite for Build 14 Fast Sync & Compression fixes:
/// 1. `client_ws.zstd/1` transport negotiation on machine sockets (+ speech skip & graceful grant/error)
/// 2. O(1) dictionary mutation (zero CoW O(N^2)) & fast winning lifecycles across 21 environments
/// 3. `card_changed` burst coalescing into `cards_changed` batches (<= 256 cards) before Rust FFI
/// 4. Skip `sessionStore.ingestHostFrameJSON` for non-bot coding thread cards
/// 5. Unblock `bot_changed` / bot roster frames from `card_changed` HoL blocking while preserving `cards_reset` -> `bot_changed` -> `cards_caught_up`
/// 6. Cursor `after` persistence across reconnects & cold restarts (without `projectPage`), cleared on `cards_reset`
final class Build14FastSyncPerfTests: XCTestCase {
    // MARK: - Helpers

    private final class CursorSpyBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _subscriptions: [(socketID: String, envID: String, topic: String, paramsJSON: String?, cursor: String?)] = []
        private var _shellCards: [NativeShellCardRecord] = []

        var subscriptions: [(socketID: String, envID: String, topic: String, paramsJSON: String?, cursor: String?)] {
            lock.withLock { _subscriptions }
        }

        func setShellCards(_ cards: [NativeShellCardRecord]) {
            lock.withLock { _shellCards = cards }
        }

        func clearSubscriptions() {
            lock.withLock { _subscriptions.removeAll() }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(
            socketID: String, environmentID: String, method: String,
            paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
        ) throws -> String {
            try inner.sendRpcRequest(
                socketID: socketID, environmentID: environmentID, method: method,
                paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(
            socketID: String, environmentID: String, topic: String,
            paramsJSON: String?, cursor: String?
        ) throws {
            lock.withLock {
                _subscriptions.append((socketID, environmentID, topic, paramsJSON, cursor))
            }
            try inner.subscribeTopic(
                socketID: socketID, environmentID: environmentID, topic: topic,
                paramsJSON: paramsJSON, cursor: cursor
            )
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
            try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
        }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            let seeded = lock.withLock { _shellCards }
            let filtered = environmentID.map { env in seeded.filter { $0.environmentID == env } } ?? seeded
            return Array(filtered.prefix(Int(limit)))
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(
            entryID: String, clientRequestID: String, environmentID: String,
            scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
                scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
            )
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
        }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
            try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
        }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func compiledRelays() -> [String] { inner.compiledRelays() }
        func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            inner.setInboundFrameHandler(handler)
        }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
            inner.setSocketCloseDetailHandler(handler)
        }
    }

    private final class RecordedDeliveryLog: @unchecked Sendable {
        struct Entry {
            let index: Int
            let frameType: String
            let coalescedCardCount: Int
            let subID: String?
            let cardCountInParsed: Int
            let rawJSON: String
        }

        private let lock = NSLock()
        private var entries: [Entry] = []

        func append(frameType: String, coalescedCardCount: Int, subID: String?, cardCountInParsed: Int, rawJSON: String) {
            lock.withLock {
                entries.append(Entry(
                    index: entries.count,
                    frameType: frameType,
                    coalescedCardCount: coalescedCardCount,
                    subID: subID,
                    cardCountInParsed: cardCountInParsed,
                    rawJSON: rawJSON
                ))
            }
        }

        var all: [Entry] { lock.withLock { entries } }
    }

    private func makeSingleHostClient(
        envID: String = "env-b14",
        bridge: CursorSpyBridge = CursorSpyBridge(),
        cardCursorStore: LiveCardCursorStore = .inMemory()
    ) -> (LiveGoatCoreClient, CursorSpyBridge) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-\(envID)",
                displayName: "Mac Studio",
                remoteNoisePubB64: Data(repeating: 0x22, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.10",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore.inMemory(),
            cardCursorStore: cardCursorStore
        )
        return (client, bridge)
    }

    // MARK: - Item 1: `client_ws.zstd/1` Negotiation & Graceful Grant/Error Handling

    func testItem1_OfferClientWsZstdInvokedOnMachineSocketsSkippedForSpeechAndGracefulOnError() {
        var calls: [(socketID: String, reqID: String, includeSchemaBinary: Bool)] = []
        let offered = UniFFINativeClientBridge.negotiateClientWsZstdOnOpen(
            socketID: "sock-mac-1",
            epoch: 3,
            wsPath: "/ws"
        ) { sock, req, includeSB in
            calls.append((sock, req, includeSB))
        }
        XCTAssertTrue(offered)
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls[0].socketID, "sock-mac-1")
        XCTAssertEqual(calls[0].reqID, "transport-zstd-sock-mac-1-3")
        XCTAssertFalse(calls[0].includeSchemaBinary, "Must keep includeSchemaBinary=false so outbound sendText stays untouched")

        // Speech routes (plain, query-bearing, percent-encoded) must be skipped.
        for speechPath in ["/ws/speech/session-1", "/ws/speech/s1?token=abc", "/%77s/speech/s2#frag"] {
            let speechOffered = UniFFINativeClientBridge.negotiateClientWsZstdOnOpen(
                socketID: "sock-speech",
                epoch: 1,
                wsPath: speechPath
            ) { sock, req, includeSB in
                calls.append((sock, req, includeSB))
            }
            XCTAssertFalse(speechOffered, "Speech path '\(speechPath)' must skip zstd negotiation")
        }
        XCTAssertEqual(calls.count, 1, "No speech route may invoke offerClientWsZstd")

        // Long socketID must still produce reqId <= 128 UTF-8 bytes (Rust transport_negotiation.rs:94).
        let longSock = String(repeating: "s", count: 128)
        let boundedReqID = UniFFINativeClientBridge.clientWsZstdOfferReqID(socketID: longSock, epoch: 99)
        XCTAssertTrue(boundedReqID.hasPrefix("transport-zstd-"))
        XCTAssertLessThanOrEqual(boundedReqID.utf8.count, 128)

        // Transport errors from offerClientWsZstd must be handled gracefully without throwing.
        enum MockTransportError: Error { case queueFull }
        let errored = UniFFINativeClientBridge.negotiateClientWsZstdOnOpen(
            socketID: "sock-mac-2",
            epoch: 1,
            wsPath: "/ws"
        ) { _, _, _ in
            throw MockTransportError.queueFull
        }
        XCTAssertFalse(errored)
    }

    // MARK: - Items 2, 3, 4, 5: 5,000 `card_changed` + 5 `bot_changed` + 1 `cards_caught_up` Burst Proof

    /// Item 5 ordering invariant: `bot_changed(old) -> cards_reset -> bot_changed(new)` must NEVER let
    /// `cards_reset` wipe `bot_changed(new)`, and interleaved `card_removed` / different `subId` flushes batches cleanly.
    func testItem5_ResetBarrierPreservesNewBotsAndFlushesBeforeCardRemovedOrSubIdChange() async throws {
        let dispatcher = UniFFINativeClientBridge.InboundFrameDispatcher(
            labelPrefix: "si.goat.test.b14.order",
            maxCoalescedCardBatchSize: 256
        )
        let frames = LiveGoatCoreClientFrames()
        let log = RecordedDeliveryLog()
        let envID = "env-order"
        let sockID = "sock-order"

        let gate = DispatchSemaphore(value: 0)
        dispatcher.bulkQueue.async { gate.wait() }

        let deliver: UniFFINativeClientBridge.BulkPriorityCoalescingQueue.DeliveryHandler = { delivery in
            let dict = delivery.preParsed?.dict
            let frameType = (dict?["type"] as? String) ?? ""
            let subID = dict?["subId"] as? String
            let cardCount = (dict?["cards"] as? [[String: Any]])?.count ?? (dict?["card"] != nil ? 1 : 0)
            log.append(
                frameType: frameType,
                coalescedCardCount: delivery.coalescedCardCount,
                subID: subID,
                cardCountInParsed: cardCount,
                rawJSON: delivery.rawJSON
            )
            frames.handleInboundFrame(
                environmentID: delivery.environmentID,
                socketID: delivery.socketID,
                rawJSON: delivery.rawJSON,
                preParsedRoot: dict,
                machineNameLookup: { $0 }
            )
        }
        let neverStale: UniFFINativeClientBridge.BulkPriorityCoalescingQueue.StalePredicate = { _, _, _ in false }

        // Old bot arrives -> cards_reset -> new bot arrives -> 3 cards (sub-A) -> card_removed -> 2 cards (sub-B)
        dispatcher.enqueueBulk(
            environmentID: envID, socketID: sockID, attachmentEpoch: 1, frameType: "bot_changed",
            rawJSON: #"{"type":"bot_changed","subId":"sub-A","bot":{"botId":"old-bot","name":"Old"}}"#,
            isStale: neverStale, deliver: deliver
        )
        dispatcher.enqueueBulk(
            environmentID: envID, socketID: sockID, attachmentEpoch: 1, frameType: "cards_reset",
            rawJSON: #"{"type":"cards_reset","subId":"sub-A"}"#,
            isStale: neverStale, deliver: deliver
        )
        dispatcher.enqueueBulk(
            environmentID: envID, socketID: sockID, attachmentEpoch: 1, frameType: "bot_changed",
            rawJSON: #"{"type":"bot_changed","subId":"sub-A","bot":{"botId":"new-bot","name":"New"}}"#,
            isStale: neverStale, deliver: deliver
        )
        for idx in 1...3 {
            dispatcher.enqueueBulk(
                environmentID: envID, socketID: sockID, attachmentEpoch: 1, frameType: "card_changed",
                rawJSON: #"{"type":"card_changed","subId":"sub-A","card":{"id":"t-\#(idx)","title":"T\#(idx)","status":"idle","updatedAt":"2026-12-21T00:00:00Z"}}"#,
                isStale: neverStale, deliver: deliver
            )
        }
        dispatcher.enqueueBulk(
            environmentID: envID, socketID: sockID, attachmentEpoch: 1, frameType: "card_removed",
            rawJSON: #"{"type":"card_removed","subId":"sub-A","threadId":"t-2"}"#,
            isStale: neverStale, deliver: deliver
        )
        for idx in 4...5 {
            dispatcher.enqueueBulk(
                environmentID: envID, socketID: sockID, attachmentEpoch: 1, frameType: "card_changed",
                rawJSON: #"{"type":"card_changed","subId":"sub-B","card":{"id":"t-\#(idx)","title":"T\#(idx)","status":"idle","updatedAt":"2026-12-21T00:00:00Z"}}"#,
                isStale: neverStale, deliver: deliver
            )
        }

        gate.signal()
        await dispatcher.waitUntilIdle()

        // Only "new-bot" must survive; "old-bot" was wiped by cards_reset!
        let bots = frames.botSettings.snapshot(for: envID).botsByID
        XCTAssertNil(bots["old-bot"], "Stale old-bot must be cleared by cards_reset")
        XCTAssertNotNil(bots["new-bot"], "New bot arriving after cards_reset must NEVER be wiped by stale reset")

        // Verify t-2 was removed cleanly and t-1, t-3, t-4, t-5 remain.
        let ids = Set(frames.liveThreads(environmentID: envID).map { HostScopedThreadID.rawThreadID(from: $0.id) })
        XCTAssertEqual(ids, ["t-1", "t-3", "t-4", "t-5"])

        // Verify exact delivery sequence: old bot -> reset -> new bot -> batch(3, sub-A) -> card_removed -> batch(2, sub-B)
        let summary = log.all.map { "\($0.frameType):\($0.cardCountInParsed):\($0.subID ?? "")" }
        XCTAssertEqual(summary, [
            "bot_changed:0:sub-A",
            "cards_reset:0:sub-A",
            "bot_changed:0:sub-A",
            "cards_changed:3:sub-A",
            "card_removed:0:sub-A",
            "cards_changed:2:sub-B",
        ])
    }

    // MARK: - Item 2: Multi-Environment (21 Hosts) Direct-Beats-Relayed Exact Winning Lifecycles & Bot Index

    func testItem2_TwentyOneEnvsDirectBeatsRelayedWinningLifecycleAndFastBotIndex() {
        let frames = LiveGoatCoreClientFrames()
        for envIdx in 1...21 {
            let envID = "env-\(envIdx)"
            var cards: [[String: Any]] = []
            for cardIdx in 1...10 {
                cards.append([
                    "id": "thr-\(envIdx)-\(cardIdx)",
                    "title": "Env \(envIdx) Card \(cardIdx)",
                    "status": "idle",
                    "appliedSeq": 10,
                    "updatedAt": "2026-12-21T00:00:00Z",
                ])
            }
            let root: [String: Any] = ["type": "cards_changed", "cards": cards]
            frames.handleInboundFrame(
                environmentID: envID,
                rawJSON: "",
                preParsedRoot: root,
                machineNameLookup: { $0 }
            )
        }

        // Hub env-1 relays a copy of env-2's card with higher appliedSeq=99: direct env-2 MUST STILL win!
        let relayedRoot: [String: Any] = [
            "type": "card_changed",
            "card": [
                "id": "thr-2-1",
                "title": "Relayed Copy",
                "status": "running",
                "appliedSeq": 99,
                "machine": ["nodeId": "env-2", "name": "Mac 2"],
                "updatedAt": "2026-12-21T00:01:00Z",
            ],
        ]
        frames.handleInboundFrame(
            environmentID: "env-1",
            rawJSON: "",
            preParsedRoot: relayedRoot,
            machineNameLookup: { $0 }
        )

        let scoped = HostScopedThreadID.format(environmentID: "env-2", threadID: "thr-2-1")
        let winner = frames.threadList.lifecycleRecord(forScopedID: scoped)
        XCTAssertEqual(winner?.transportEnvironmentID, "env-2", "Direct paired transport must beat relayed copy")
        XCTAssertEqual(winner?.appliedSeq, 10)

        let botIndex = frames.liveThreadsIndexForBots()
        XCTAssertEqual(botIndex.byMachineAndRaw["env-2"]?["thr-2-1"]?.title, "Env 2 Card 1")
        XCTAssertEqual(botIndex.byMachineAndRaw.count, 21)
    }

    // MARK: - C-Gate R1 Regressions: Byte Ceiling, Atomic Disk Baseline & Persistence Ordering

    func testCGateR1_P2_CoalescedBatchRespectsByteCeiling() async throws {
        let dispatcher = UniFFINativeClientBridge.InboundFrameDispatcher(
            labelPrefix: "si.goat.test.b14.bytes",
            maxCoalescedCardBatchSize: 256,
            maxCoalescedCardBatchBytes: 600
        )
        let log = RecordedDeliveryLog()
        let gate = DispatchSemaphore(value: 0)
        dispatcher.bulkQueue.async { gate.wait() }

        let bigTitle = String(repeating: "A", count: 160)
        for idx in 1...10 {
            let raw = #"{"type":"card_changed","subId":"sub-b","card":{"id":"t-\#(idx)","title":"\#(bigTitle)","status":"idle"}}"#
            dispatcher.enqueueBulk(
                environmentID: "env-b",
                socketID: "sock-b",
                attachmentEpoch: 1,
                frameType: "card_changed",
                rawJSON: raw,
                isStale: { _, _, _ in false },
                deliver: { delivery in
                    let dict = delivery.preParsed?.dict
                    let count = (dict?["cards"] as? [[String: Any]])?.count ?? (dict?["card"] != nil ? 1 : 0)
                    log.append(
                        frameType: (dict?["type"] as? String) ?? "",
                        coalescedCardCount: delivery.coalescedCardCount,
                        subID: dict?["subId"] as? String,
                        cardCountInParsed: count,
                        rawJSON: delivery.rawJSON
                    )
                }
            )
        }
        gate.signal()
        await dispatcher.waitUntilIdle()

        XCTAssertEqual(log.all.reduce(0) { $0 + $1.cardCountInParsed }, 10, "Zero card drops under byte ceiling")
        XCTAssertGreaterThanOrEqual(log.all.count, 3, "Byte ceiling must split 10 ~220B cards into multiple bounded batches")
        for entry in log.all {
            XCTAssertLessThanOrEqual(entry.rawJSON.utf8.count, 650)
        }
    }

    func testCGateR1_P1_CursorStoreRejectsInvalidCardSeqAndClearNeverResurrectsOnDisk() async throws {
        XCTAssertNil(LiveCardCursorStore.applyCaughtUp(heldJSON: nil, incomingCursor: ["epoch": "e1", "cardSeq": NSNull()], isDelta: false))
        XCTAssertNil(LiveCardCursorStore.applyCaughtUp(heldJSON: nil, incomingCursor: ["epoch": "e1", "cardSeq": "not-a-num"], isDelta: false))
        XCTAssertNil(LiveCardCursorStore.applyCaughtUp(heldJSON: nil, incomingCursor: ["epoch": "e1", "cardSeq": true], isDelta: false))

        let tmpDir = FileManager.default.temporaryDirectory.appendingPathComponent("b14-cursor-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tmpDir) }
        let fileURL = tmpDir.appendingPathComponent("card-cursors-v2.json")

        let writer = LiveCardCursorStore(fileURL: fileURL)
        let cardRaw = #"{"id":"thr-1","title":"Keep","status":"idle"}"#
        _ = writer.recordCaughtUp(
            environmentID: "env-disk",
            cursorObject: ["epoch": "ep-1", "cardSeq": 10],
            isDelta: false,
            rawCardsForAtomicBaseline: [cardRaw]
        )
        writer.clear(environmentID: "env-disk")
        await writer.waitUntilPersistedForTesting()

        let reloaded = LiveCardCursorStore(fileURL: fileURL)
        XCTAssertNil(reloaded.cursor(for: "env-disk"), "Cleared cursor must never resurrect on disk reload")
        XCTAssertNil(reloaded.coldStartBaseline(for: "env-disk"))
    }

    // MARK: - Item 6: Cursor `after` Persistence Across Reconnects, Cold Restarts, Delta Merges & `cards_reset`

    func testItem6_CardsCaughtUpCursorPersistsAcrossReconnectColdRestartAndResetsCleanly() async throws {
        let envID = "env-b14-cursor"
        let sharedCursorStore = LiveCardCursorStore.inMemory()
        let spy = CursorSpyBridge()
        let (client, _) = makeSingleHostClient(envID: envID, bridge: spy, cardCursorStore: sharedCursorStore)

        // 1. Initial connect without baseline -> cursor=nil WITH projectPage.
        spy.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-1", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        spy.inner.sayHello(environmentID: envID, socketID: "sock-1")
        await client.waitForDrainIdle()

        let firstSub = try XCTUnwrap(spy.subscriptions.last(where: { $0.topic == "subscribe_cards" }))
        XCTAssertNil(firstSub.cursor, "First connect without baseline must send cursor=nil")
        let firstParams = firstSub.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        XCTAssertNotNil(firstParams?["projectPage"], "First connect with cursor=nil must include projectPage")

        // 2. Host streams local + relayed cards (with full lifecycle/project/pin/preview metadata) + whole + delta caught_up.
        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"card_changed","subId":"s1","card":{"id":"thr-1","title":"Hello","projectId":"proj-1","status":"idle","settledAt":"2026-12-21T00:00:00Z","pinOrderKey":"n","latestAnswerExcerpt":"Done preview","appliedSeq":42,"updatedAt":"2026-12-21T00:00:00Z"}}"#
        )
        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"card_changed","subId":"s1","card":{"id":"thr-remote-1","title":"Peer Card","status":"running","machine":{"nodeId":"peer-a","name":"Peer A"},"appliedSeq":7,"updatedAt":"2026-12-21T00:01:00Z"}}"#
        )
        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"cards_caught_up","subId":"s1","cursor":{"epoch":"ep-1","cardSeq":9597,"remotes":[{"nodeId":"peer-a","epoch":"ep-a","cardSeq":42}]}}"#
        )
        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"cards_caught_up","subId":"s1","delta":true,"cursor":{"epoch":"ep-1","cardSeq":9598,"remotes":[{"nodeId":"peer-b","epoch":"ep-b","cardSeq":7}]}}"#
        )
        await client.waitForDrainIdle()

        // 3. Disconnect & reconnect -> sends merged cursor WITHOUT projectPage!
        spy.clearSubscriptions()
        spy.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-1", state: "disconnected", detail: "closeCode=1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        spy.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-2", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        spy.inner.sayHello(environmentID: envID, socketID: "sock-2")
        await client.waitForDrainIdle()

        let reconnectSub = try XCTUnwrap(spy.subscriptions.last(where: { $0.topic == "subscribe_cards" }))
        let reconnectCursorJSON = try XCTUnwrap(reconnectSub.cursor, "Reconnect MUST send persisted cards_caught_up cursor")
        let reconnectCursor = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(reconnectCursorJSON))
        XCTAssertEqual(reconnectCursor["epoch"] as? String, "ep-1")
        XCTAssertEqual((reconnectCursor["cardSeq"] as? NSNumber)?.intValue, 9598)
        let reconnectRemotes = (reconnectCursor["remotes"] as? [[String: Any]])?.compactMap { $0["nodeId"] as? String }
        XCTAssertEqual(reconnectRemotes, ["peer-a", "peer-b"], "Delta caught_up must merge remotes sorted by nodeId")
        let reconnectParams = reconnectSub.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        XCTAssertNil(reconnectParams?["projectPage"], "Reconnect with non-empty cursor MUST omit projectPage")

        // 4. Cold restart WITH atomic baseline (<= 512 KiB) -> resumes persisted cursor WITHOUT projectPage
        //    and losslessly restores BOTH local + remote cards AND ThreadList lifecycle/project/pin/preview metadata!
        let coldSpyWithBaseline = CursorSpyBridge()
        let (coldClient, _) = makeSingleHostClient(envID: envID, bridge: coldSpyWithBaseline, cardCursorStore: sharedCursorStore)
        coldSpyWithBaseline.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-cold-1", state: "connected", detail: nil)],
            hasMore: false
        ))
        await coldClient.waitForDrainIdle()
        coldSpyWithBaseline.inner.sayHello(environmentID: envID, socketID: "sock-cold-1")
        await coldClient.waitForDrainIdle()
        let coldSub = try XCTUnwrap(coldSpyWithBaseline.subscriptions.last(where: { $0.topic == "subscribe_cards" }))
        XCTAssertEqual(coldSub.cursor, reconnectCursorJSON, "Cold restart with atomic baseline must resume persisted cursor")
        let coldParams = coldSub.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        XCTAssertNil(coldParams?["projectPage"], "Cold restart cursor resume must omit projectPage")
        let restoredThreads = coldClient.frames.liveThreads(environmentID: envID)
        XCTAssertEqual(restoredThreads.count, 2, "Both local and relayed remote peer cards must restore losslessly")
        let restoredLocal = try XCTUnwrap(restoredThreads.first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-1" }))
        XCTAssertEqual(restoredLocal.projectID, "proj-1")
        XCTAssertEqual(restoredLocal.previewText, "Done preview")
        XCTAssertTrue(restoredLocal.isPinned)
        let restoredLifecycle = coldClient.frames.threadList.lifecycleRecord(forScopedID: restoredLocal.id)
        XCTAssertEqual(restoredLifecycle?.settled, true, "ThreadList lifecycle settled flag must survive cold-start baseline restore")
        XCTAssertEqual(restoredLifecycle?.appliedSeq, 42)
        XCTAssertTrue(restoredThreads.contains(where: { $0.machineID == "peer-a" }), "Relayed remote peer card must survive cold-start restore")

        // 5. Cold restart when atomic baseline is absent (e.g. fresh store or >512 KiB overflow) -> NEVER sends cursor!
        let overflowStore = LiveCardCursorStore.inMemory(maxBaselineBytes: 1024)
        _ = overflowStore.recordCaughtUp(
            environmentID: envID,
            cursorObject: ["epoch": "ep-big", "cardSeq": 9597],
            isDelta: false,
            rawCardsForAtomicBaseline: nil
        )
        let emptySpy = CursorSpyBridge()
        let (emptyColdClient, _) = makeSingleHostClient(envID: envID, bridge: emptySpy, cardCursorStore: overflowStore)
        emptySpy.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-empty-1", state: "connected", detail: nil)],
            hasMore: false
        ))
        await emptyColdClient.waitForDrainIdle()
        emptySpy.inner.sayHello(environmentID: envID, socketID: "sock-empty-1")
        await emptyColdClient.waitForDrainIdle()
        let emptySub = try XCTUnwrap(emptySpy.subscriptions.last(where: { $0.topic == "subscribe_cards" }))
        XCTAssertNil(emptySub.cursor, "Cold restart without lossless atomic baseline must NOT send cursor")
        XCTAssertNotNil(emptySub.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["projectPage"])

        // 6. Machine-scoped cards_reset prunes only that remote; full cards_reset clears cursor & restores projectPage!
        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-2",
            rawJSON: #"{"type":"cards_reset","subId":"s1","machine":{"nodeId":"peer-a","name":"Peer A"}}"#
        )
        await client.waitForDrainIdle()
        let afterRemoteResetJSON = try XCTUnwrap(sharedCursorStore.cursor(for: envID))
        let afterRemoteReset = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(afterRemoteResetJSON))
        let remainingRemotes = (afterRemoteReset["remotes"] as? [[String: Any]])?.compactMap { $0["nodeId"] as? String }
        XCTAssertEqual(remainingRemotes, ["peer-b"], "Machine-scoped cards_reset must remove only peer-a from cursor")

        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-2",
            rawJSON: #"{"type":"cards_reset","subId":"s1"}"#
        )
        await client.waitForDrainIdle()
        XCTAssertNil(sharedCursorStore.cursor(for: envID), "Full cards_reset must clear persisted cursor")

        spy.clearSubscriptions()
        spy.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-2", state: "disconnected", detail: "closeCode=1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        spy.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-3", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        spy.inner.sayHello(environmentID: envID, socketID: "sock-3")
        await client.waitForDrainIdle()

        let postResetSub = try XCTUnwrap(spy.subscriptions.last(where: { $0.topic == "subscribe_cards" }))
        XCTAssertNil(postResetSub.cursor, "Reconnect after full cards_reset must send cursor=nil")
        let postResetParams = postResetSub.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        XCTAssertNotNil(postResetParams?["projectPage"], "Reconnect after full cards_reset must restore projectPage")
    }
}
