import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for iOS TestFlight Build 16:
/// 1. Repeated `cards_caught_up` (push/1 incremental delta & cursor ticks) must NOT re-log
///    `"Cards caught up count=9630"`, bust `workspaceDataRevision`, or trigger urgent rebuild storms.
/// 2. Same-process reconnect `subscribe_cards` MUST preserve the in-memory cursor (`after`) without `projectPage`.
/// 3. `trimMemoryForSystemWarning()` & `GoatMemoryPressureHandler` MUST evict volatile Swift caches
///    (including snapshot + derived frame caches) and report real non-zero reclaimed bytes (never `trimmed=0`).
/// 4. Zero retain cycles (`weak` dealloc) across repeated soak bursts + `autoreleasepool` on Tokio/snapshot paths.
/// 5. `< Back` (`setTabActive(true)`) and viewing/scrolling large (1,500+ / 9,630-card) Threads Lists
///    must NEVER run synchronous O(N) MainActor lookup/partition rebuilds.
final class Build16SoakMemoryLeakKillerTests: XCTestCase {
    private static var repoMobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.repoMobileIOSRoot
            .appendingPathComponent("Sources")
            .appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    private final class AtomicInt: @unchecked Sendable {
        private let lock = NSLock()
        private var _value = 0
        func increment() { lock.withLock { _value += 1 } }
        var value: Int { lock.withLock { _value } }
    }

    private final class LogCapture: @unchecked Sendable {
        private let lock = NSLock()
        private var messages: [String] = []
        func append(_ msg: String) { lock.withLock { messages.append(msg) } }
        var all: [String] { lock.withLock { messages } }
    }

    private final class ZeroBridgeTrimFake: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _subscribed: [(environmentID: String, socketID: String, topic: String, paramsJSON: String?, cursor: String?)] = []
        var subscribed: [(environmentID: String, socketID: String, topic: String, paramsJSON: String?, cursor: String?)] {
            lock.withLock { _subscribed }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            lock.withLock { _subscribed.append((environmentID, socketID, topic, paramsJSON, cursor)) }
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        /// Simulates real iOS UniFFI where `engineScopes == 0` when no legacy routed engine scopes exist.
        func trimMemory() -> NativeTrimReport { NativeTrimReport(freedBytes: 0) }
        func compiledRelays() -> [String] { inner.compiledRelays() }
        func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
    }

    private func makeLiveClient(
        envID: String = "env-b16",
        bridge: ZeroBridgeTrimFake = ZeroBridgeTrimFake()
    ) -> (LiveGoatCoreClient, ZeroBridgeTrimFake) {
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b16.soak.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-\(envID)",
                displayName: "Hub Mac",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.16",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: .inMemory(),
            cardCursorStore: .inMemory()
        )
        client.workspaceBurstCoalesceNanoseconds = 0
        client.lock.withLock {
            client.socketIDByEnv[envID] = "sock-b16-1"
            client.connectionStatusByEnv[envID] = .online
        }
        return (client, bridge)
    }

    private func makeLargeThreadSet(count: Int, envID: String = "env-b16") -> [ThreadSummary] {
        var threads: [ThreadSummary] = []
        threads.reserveCapacity(count)
        let base = Date(timeIntervalSince1970: 1_766_000_000)
        for idx in 0..<count {
            let isChild = idx > 0 && idx % 5 == 0
            threads.append(ThreadSummary(
                id: "\(envID)::thr-\(idx)",
                title: "Thread \(idx)",
                projectName: "goat",
                machineName: "Hub Mac",
                previewText: "Preview \(idx)",
                runState: idx == 2 ? .running : .idle,
                unreadCount: idx == 1 ? 1 : 0,
                isPinned: idx == 0,
                isArchived: false,
                isOwnedAgent: true,
                machineID: envID,
                status: idx == 2 ? .working : .ready,
                projectID: "proj-goat",
                projectTitle: "goat",
                updatedAt: base.addingTimeInterval(TimeInterval(-idx * 60)),
                lastPromptAt: base.addingTimeInterval(TimeInterval(-idx * 60)),
                parentThreadID: isChild ? "thr-\(idx - 1)" : nil
            ))
        }
        return threads
    }

    // MARK: - P0-1: Repeated Incremental `cards_caught_up` Must Not Spam Logs or Bust Workspace Cache

    func testP0_1_RepeatedIncrementalCardsCaughtUpDoesNotSpamLogsOrBustWorkspaceRevision() async throws {
        let (client, bridge) = makeLiveClient(envID: "env-b16")
        let logs = LogCapture()
        GoatCoreLog.setTestSink { _, message in logs.append(message) }
        defer { GoatCoreLog.setTestSink(nil) }

        // Seed 50 cards + initial cards_caught_up.
        let cards: [[String: Any]] = (0..<50).map { i in
            [
                "id": "thr-\(i)",
                "title": "Thread \(i)",
                "status": "idle",
                "appliedSeq": 10,
                "updatedAt": "2026-12-21T10:00:00Z",
            ]
        }
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards])
        )
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_caught_up",
                "delta": false,
                "cursor": ["epoch": "ep-1", "cardSeq": 50],
            ])
        )

        let caughtUpLogsAfterInitial = logs.all.filter { $0.contains("Cards caught up") }.count
        XCTAssertEqual(caughtUpLogsAfterInitial, 1, "Initial cards_caught_up should log once")

        let revisionAfterInitial = client.frames.workspaceDataRevision
        let notifCount = AtomicInt()
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange,
            object: nil,
            queue: nil
        ) { _ in notifCount.increment() }
        defer { NotificationCenter.default.removeObserver(observer) }

        // Simulate 25 periodic push/1 incremental `cards_caught_up` frames (every 6-15s over 6 min)
        // with cursor advances across 21 remote hosts and ZERO card mutations.
        for seq in 51...75 {
            bridge.inner.emitInboundFrame(
                environmentID: "env-b16",
                socketID: "sock-b16-1",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "cards_caught_up",
                    "delta": true,
                    "cursor": [
                        "epoch": "ep-1",
                        "cardSeq": seq,
                        "remotes": [
                            ["nodeId": "node-remote-\(seq % 5)", "epoch": "r-ep", "cardSeq": seq],
                        ],
                    ],
                ])
            )
        }

        let caughtUpLogsAfterBurst = logs.all.filter { $0.contains("Cards caught up") }.count
        XCTAssertEqual(
            caughtUpLogsAfterBurst,
            1,
            "Incremental push/1 cards_caught_up must NEVER spam 'Cards caught up count=...' logs (got \(caughtUpLogsAfterBurst))"
        )
        XCTAssertEqual(
            client.frames.workspaceDataRevision,
            revisionAfterInitial,
            "Incremental cursor-only cards_caught_up with 0 card changes must NOT bust workspaceDataRevision"
        )
        XCTAssertEqual(
            notifCount.value,
            0,
            "Incremental cursor-only cards_caught_up must NOT trigger urgent workspace notification storms"
        )
        let savedCursor = try XCTUnwrap(client.frames.cardCursorStore.cursor(for: "env-b16"))
        XCTAssertTrue(savedCursor.contains("\"cardSeq\":75"), "In-memory cursor must still advance to latest seq 75")

        // A genuine full local cards_reset followed by cards_caught_up MUST still log and catch up once.
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_reset"])
        )
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_caught_up",
                "delta": false,
                "cursor": ["epoch": "ep-2", "cardSeq": 1],
            ])
        )
        let caughtUpLogsAfterReset = logs.all.filter { $0.contains("Cards caught up") }.count
        XCTAssertEqual(caughtUpLogsAfterReset, 2, "Fresh cards_caught_up after full cards_reset must log once")
    }

    // MARK: - P0-2: Real Memory Trim Evicts Snapshot/Frame Caches & Reports Reclaimed Bytes (Never trimmed=0)

    func testP0_2_TrimMemoryReclaimsSnapshotAndFrameCachesAndReportsNonZeroBytes() async throws {
        let (client, bridge) = makeLiveClient(envID: "env-b16")
        let cards: [[String: Any]] = (0..<200).map { i in
            [
                "id": "thr-\(i)",
                "title": "Thread \(i)",
                "status": "idle",
                "appliedSeq": i + 1,
                "updatedAt": "2026-12-21T10:00:00Z",
            ]
        }
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards])
        )
        // Populate cachedWorkspaceSnapshot, frames.cachedAllLiveThreads, and uploaded attachment preview cache.
        _ = await client.buildWorkspaceSnapshotAsync(shellCards: nil)
        client.cacheUploadedAttachmentPreview(
            environmentID: "env-b16",
            attachmentID: "att-leak-1",
            data: Data(repeating: 0xAB, count: 65_536)
        )
        XCTAssertNotNil(client.lock.withLock { client.cachedWorkspaceSnapshot })

        // Even when Rust bridge.trimMemory() returns 0 (real device when engineScopes == 0),
        // trimMemoryForSystemWarning() must reclaim volatile Swift caches and report freedBytes > 0!
        let report = client.trimMemoryForSystemWarning()
        XCTAssertGreaterThan(
            report.freedBytes,
            0,
            "trimMemoryForSystemWarning() must never report freedBytes=0 when volatile Swift caches were evicted"
        )
        XCTAssertNil(
            client.lock.withLock { client.cachedWorkspaceSnapshot },
            "trimMemoryForSystemWarning() must evict cachedWorkspaceSnapshot"
        )
        XCTAssertNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b16", attachmentID: "att-leak-1"))
    }

    func testP0_2B_TokioSocketCallbacksAndWorkspaceSnapshotWrapObjCWorkInAutoreleasepool() throws {
        let socketsSource = try readSource("Core/FFI/UniFFINativeClientBridge+SocketsAndPairing.swift")
        XCTAssertTrue(
            socketsSource.contains("func onPassthroughFrame") && socketsSource.contains("autoreleasepool"),
            "ManagedSocketBridgeListener Tokio callbacks must wrap ObjC-bridged work in autoreleasepool"
        )
        let snapshotSource = try readSource("Core/Transport/LiveGoatCoreClient+WorkspaceSnapshot.swift")
        XCTAssertTrue(
            snapshotSource.contains("autoreleasepool"),
            "buildWorkspaceSnapshot on Swift Concurrency cooperative threads must wrap ObjC work in autoreleasepool"
        )
    }

    // MARK: - P0-3: Zero Retain Cycles Across Repeated Bursts & Memory Trims

    func testP0_3_LiveClientAndMemoryHandlerDeallocateCleanlyAfterSoakBursts() async throws {
        weak var weakClient: LiveGoatCoreClient?
        weak var weakHandler: GoatMemoryPressureHandler?

        do {
            let (client, bridge) = makeLiveClient(envID: "env-dealloc")
            weakClient = client
            let handler = GoatMemoryPressureHandler(
                imageCache: GoatImageCache(countLimit: 4, totalCostLimit: 1024 * 1024, diskCache: nil),
                botAvatarCache: BotAvatarImageCache(maxEntries: 4),
                sentAttachmentCache: SentAttachmentByteCache(maxMemoryBytes: 64 * 1024, maxMemoryCount: 4, diskDirectory: nil),
                urlCache: URLCache(memoryCapacity: 1024, diskCapacity: 0, directory: nil),
                clearParserCaches: {},
                trimScrollbackCaches: {},
                liveClientTrim: { [weak client] in client?.trimMemoryForSystemWarning() ?? NativeTrimReport(freedBytes: 0) },
                notificationCenter: nil,
                memoryWarningNotificationName: nil
            )
            weakHandler = handler

            for burst in 1...10 {
                let card: [String: Any] = [
                    "id": "thr-\(burst % 5)",
                    "title": "Burst \(burst)",
                    "status": "running",
                    "appliedSeq": burst,
                    "updatedAt": "2026-12-21T10:00:00Z",
                ]
                bridge.inner.emitInboundFrame(
                    environmentID: "env-dealloc",
                    socketID: "sock-b16-1",
                    rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "card_changed", "card": card])
                )
                bridge.inner.emitInboundFrame(
                    environmentID: "env-dealloc",
                    socketID: "sock-b16-1",
                    rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                        "type": "cards_caught_up",
                        "delta": true,
                        "cursor": ["epoch": "ep-d", "cardSeq": burst],
                    ])
                )
                _ = await client.buildWorkspaceSnapshotAsync(shellCards: nil)
            }
            _ = await handler.handleMemoryWarningAsync()
        }

        for _ in 0..<40 where weakClient != nil || weakHandler != nil {
            await Task.yield()
        }
        XCTAssertNil(weakClient, "LiveGoatCoreClient must deallocate with zero retain cycles after soak bursts")
        XCTAssertNil(weakHandler, "GoatMemoryPressureHandler must deallocate with zero retain cycles")
    }

    // MARK: - P0-4: `< Back` & Large Threads List Must Not Run Synchronous O(N) MainActor Work

    @MainActor
    func testP0_4_ThreadsViewModelBackReturnDoesNotSynchronouslyRebuildLargeLookupIndexOnMainActor() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.p04.\(UUID().uuidString)")!)
        )
        let threads = makeLargeThreadSet(count: 1_200, envID: "env-b16")
        await vm.loadPage { _ in
            ThreadPageResult(items: Array(threads.prefix(50)), nextCursor: nil, hasMore: true, totalCount: threads.count)
        }

        // Prime initial snapshot while active.
        let initialListed = vm.listedThreads(workspaceThreads: threads, selectedThreadID: nil)
        let initialLayout = vm.layout(threads: initialListed, selectedThreadID: nil)
        vm.lastActiveRenderSnapshot = ThreadsViewModel.ActiveRenderSnapshot(
            threads: initialListed,
            machines: [],
            bots: [],
            botSessionIDs: [],
            projectOptions: vm.projectOptions(from: initialListed),
            layout: initialLayout
        )

        // Simulate pushing ThreadDetail (tab becomes inactive) and receiving a live thread update while away.
        vm.setTabActive(false)
        var updatedThreads = threads
        updatedThreads[2] = ThreadSummary(
            id: updatedThreads[2].id,
            title: "Updated While In Detail",
            projectName: updatedThreads[2].projectName,
            machineName: updatedThreads[2].machineName,
            previewText: "New preview",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: updatedThreads[2].machineID,
            status: .working,
            projectID: updatedThreads[2].projectID,
            projectTitle: updatedThreads[2].projectTitle,
            updatedAt: Date()
        )
        vm.noteWorkspaceThreads(updatedThreads)

        // Simulate pressing `< Back` (tab becomes active again).
        let lookupBuildsBeforeBack = vm.perfLiveLookupIndexBuildCount
        let layoutComputesBeforeBack = vm.perfLayoutComputeCount
        let hostRevBeforeBack = vm.hostRevision

        vm.setTabActive(true)

        // Immediately after `< Back`, hostRevision must be deferred until pop transition settles (not fired mid-animation).
        XCTAssertEqual(
            vm.hostRevision,
            hostRevBeforeBack,
            "setTabActive(true) on < Back must defer pending hostRevision bump until pop animation settles"
        )
        XCTAssertEqual(
            vm.perfLiveLookupIndexBuildCount,
            lookupBuildsBeforeBack,
            "< Back must not synchronously rebuild LiveThreadsLookupIndex on MainActor"
        )
        XCTAssertEqual(
            vm.perfLayoutComputeCount,
            layoutComputesBeforeBack,
            "< Back must not synchronously rebuild ThreadListPartition layout on MainActor"
        )
    }

    // MARK: - P0-1B: Same-Process Reconnect Preserves `subscribe_cards` Cursor (`after`) Without `projectPage`

    func testP0_1B_ReconnectSubscribeCardsPreservesCursorThroughReplayedSubscriptionPath() throws {
        let (client, bridge) = makeLiveClient(envID: "env-b16")
        // First register initial host subscriptions on sock-b16-1 so `rpcSession.hasRetainedSubscriptions`
        // is true and reconnect exercises the `replayed` branch in `emitInitialHostSubscriptions`.
        client.emitInitialHostSubscriptions(environmentID: "env-b16", socketID: "sock-b16-1")
        client.sendHeldFirstCards(environmentID: "env-b16", socketID: "sock-b16-1") // The wait for the hello is over.
        XCTAssertTrue(client.frames.rpcSession.hasRetainedSubscriptions(for: "env-b16"))

        let cards: [[String: Any]] = (0..<10).map { i in
            [
                "id": "thr-\(i)",
                "title": "Thread \(i)",
                "status": "idle",
                "appliedSeq": i + 1,
                "updatedAt": "2026-12-21T10:00:00Z",
            ]
        }
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards])
        )
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_caught_up",
                "delta": false,
                "cursor": ["epoch": "ep-reconnect", "cardSeq": 42],
            ])
        )

        // Simulate reconnect on sock-b16-2 via the `replayed` branch; must send `after` cursor
        // and strip `projectPage` so the host streams only deltas instead of all 9,630 cards.
        client.emitInitialHostSubscriptions(environmentID: "env-b16", socketID: "sock-b16-2")
        client.sendHeldFirstCards(environmentID: "env-b16", socketID: "sock-b16-2") // The wait for the hello is over.

        let cardSubs = bridge.subscribed.filter { $0.topic == "subscribe_cards" && $0.socketID == "sock-b16-2" }
        XCTAssertEqual(cardSubs.count, 1)
        let sub = try XCTUnwrap(cardSubs.first)
        let cursor = try XCTUnwrap(sub.cursor, "Replayed reconnect subscribe_cards must send saved cursor")
        XCTAssertTrue(cursor.contains("ep-reconnect"))
        XCTAssertTrue(cursor.contains("\"cardSeq\":42"))
        XCTAssertFalse(
            sub.paramsJSON?.contains("projectPage") ?? false,
            "Incremental reconnect subscribe_cards with cursor must strip projectPage"
        )
    }

    // MARK: - P0-2C: `GoatMemoryPressureHandler` Logs Real Reclaimed Counts & Notifies `ThreadsViewModel`

    @MainActor
    func testP0_2C_MemoryPressureHandlerLogsRealReclaimedCountsAndTrimsThreadsViewModelCaches() async throws {
        let (client, bridge) = makeLiveClient(envID: "env-b16")
        let cards: [[String: Any]] = (0..<120).map { i in
            [
                "id": "thr-\(i)",
                "title": "Thread \(i)",
                "status": "idle",
                "appliedSeq": i + 1,
                "updatedAt": "2026-12-21T10:00:00Z",
            ]
        }
        bridge.inner.emitInboundFrame(
            environmentID: "env-b16",
            socketID: "sock-b16-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards])
        )
        _ = await client.buildWorkspaceSnapshotAsync(shellCards: nil)

        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.p02c.\(UUID().uuidString)")!)
        )
        let threads = makeLargeThreadSet(count: 120, envID: "env-b16")
        await vm.loadPage { _ in
            ThreadPageResult(items: Array(threads.prefix(20)), nextCursor: nil, hasMore: true, totalCount: threads.count)
        }
        _ = vm.listedThreads(workspaceThreads: threads, selectedThreadID: nil)
        XCTAssertNotNil(vm.cachedLiveLookupIndex)
        XCTAssertNotNil(vm.cachedListedThreads)

        let center = NotificationCenter()
        let trimNotified = expectation(description: "volatile caches trim notification delivered")
        let trimObserver = center.addObserver(
            forName: .goatVolatileCachesShouldTrim,
            object: nil,
            queue: .main
        ) { _ in
            MainActor.assumeIsolated {
                vm.trimVolatileCaches()
                trimNotified.fulfill()
            }
        }
        defer { center.removeObserver(trimObserver) }

        let logs = LogCapture()
        GoatCoreLog.setTestSink { _, message in logs.append(message) }
        defer { GoatCoreLog.setTestSink(nil) }

        let handler = GoatMemoryPressureHandler(
            imageCache: GoatImageCache(countLimit: 4, totalCostLimit: 1024 * 1024, diskCache: nil),
            botAvatarCache: BotAvatarImageCache(maxEntries: 4),
            sentAttachmentCache: SentAttachmentByteCache(maxMemoryBytes: 64 * 1024, maxMemoryCount: 4, diskDirectory: nil),
            urlCache: URLCache(memoryCapacity: 1024, diskCapacity: 0, directory: nil),
            clearParserCaches: {},
            trimScrollbackCaches: {},
            liveClientTrim: { client.trimMemoryForSystemWarning() },
            notificationCenter: center,
            memoryWarningNotificationName: nil
        )

        let report = await handler.handleMemoryWarningAsync()
        XCTAssertGreaterThan(report.nativeTrimFreedBytes, 0)
        XCTAssertGreaterThan(report.trimmedCacheEntries, 0)
        XCTAssertGreaterThan(report.reclaimedVolatileBytes, 0)

        let warningLog = try XCTUnwrap(logs.all.last(where: { $0.contains("Memory warning handled:") }))
        XCTAssertFalse(
            warningLog.contains("trimmed=0 "),
            "Memory warning log must report real trimmed bytes instead of trimmed=0 (got: \(warningLog))"
        )
        XCTAssertTrue(warningLog.contains("volatileEntries="))

        await fulfillment(of: [trimNotified], timeout: 2.0)
        XCTAssertNil(vm.cachedLiveLookupIndex, "ThreadsViewModel must evict cachedLiveLookupIndex on memory trim")
        XCTAssertNil(vm.cachedListedThreads, "ThreadsViewModel must evict cachedListedThreads on memory trim")
    }

    // MARK: - P0-4B: Large-Fleet Off-MainActor Background Projection + Post-Settle `< Back` Flush

    @MainActor
    func testP0_4B_LargeFleetProjectsOffMainActorAndFlushesDeferredBackReturnAfterSettle() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.p04b.\(UUID().uuidString)")!)
        )
        vm.backReturnSettleDelayNanoseconds = 20_000_000 // 20ms deterministic settle window for test
        let threads = makeLargeThreadSet(count: 1_200, envID: "env-b16")
        await vm.loadPage { _ in
            ThreadPageResult(items: Array(threads.prefix(50)), nextCursor: nil, hasMore: true, totalCount: threads.count)
        }

        // First render on a 1,200-thread fleet returns immediately on MainActor using only the 50-row
        // host page (zero MainActor LiveThreadsLookupIndex build!) and schedules background projection.
        let quick = vm.resolveRenderSnapshot(
            active: true,
            workspaceThreads: threads,
            machines: [],
            bots: [],
            selectedThreadID: nil
        )
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 0, "Large fleet must never build LiveThreadsLookupIndex synchronously on MainActor")
        XCTAssertEqual(quick.threads.count, 50, "First frame must render lightweight host page immediately")

        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionCount, 1)
        XCTAssertEqual(vm.perfBackgroundProjectionOffMainCount, 1, "Background projection must execute off MainThread")
        let projected = vm.resolveRenderSnapshot(
            active: true,
            workspaceThreads: threads,
            machines: [],
            bots: [],
            selectedThreadID: nil
        )
        // Projected snapshot includes foldable children attached to the 50-row page + active working thread.
        XCTAssertGreaterThan(projected.threads.count, 50)
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 0)

        // Simulate pushing ThreadDetail and receiving a live update while away.
        vm.setTabActive(false)
        var updated = threads
        updated[2] = ThreadSummary(
            id: updated[2].id,
            title: "Updated Offscreen",
            projectName: updated[2].projectName,
            machineName: updated[2].machineName,
            previewText: "Fresh",
            runState: .running,
            unreadCount: 1,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: updated[2].machineID,
            status: .working,
            projectID: updated[2].projectID,
            projectTitle: updated[2].projectTitle,
            updatedAt: Date()
        )
        vm.noteWorkspaceThreads(updated)

        // Pressing `< Back` renders the already-projected snapshot in 0ms without blocking MainActor.
        let hostRevBefore = vm.hostRevision
        vm.setTabActive(true)
        let duringPop = vm.resolveRenderSnapshot(
            active: true,
            workspaceThreads: updated,
            machines: [],
            bots: [],
            selectedThreadID: nil
        )
        XCTAssertEqual(duringPop.threads.count, projected.threads.count)
        XCTAssertEqual(vm.hostRevision, hostRevBefore, "hostRevision must stay deferred during pop transition")
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 0)

        // Once the settle window finishes, the deferred background projection & hostRevision flush off-MainActor!
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.hostRevision, hostRevBefore + 1, "Deferred hostRevision must flush once < Back pop settles")
        XCTAssertEqual(vm.perfBackgroundProjectionOffMainCount, 2, "Deferred post-settle projection must run off MainThread")
        XCTAssertEqual(
            vm.projectedRenderSnapshot?.threads.first(where: { $0.id == updated[2].id })?.title,
            "Updated Offscreen"
        )
    }

    // MARK: - P0-4C: `ThreadsViewModel` + `ThreadsListBackgroundProjector` Zero Retain Cycles

    @MainActor
    func testP0_4C_ThreadsViewModelAndBackgroundProjectorDeallocateCleanly() async throws {
        weak var weakVM: ThreadsViewModel?
        weak var weakProjector: ThreadsListBackgroundProjector?

        do {
            let vm = ThreadsViewModel(
                preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.p04c.\(UUID().uuidString)")!)
            )
            vm.backReturnSettleDelayNanoseconds = 5_000_000
            weakVM = vm
            weakProjector = vm.backgroundProjector

            let threads = makeLargeThreadSet(count: 600, envID: "env-b16")
            await vm.loadPage { _ in
                ThreadPageResult(items: Array(threads.prefix(25)), nextCursor: nil, hasMore: true, totalCount: threads.count)
            }
            _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
            await vm.waitForBackgroundProjectionIdle()
            vm.setTabActive(false)
            vm.setTabActive(true)
            await vm.waitForBackgroundProjectionIdle()
        }

        for _ in 0..<40 where weakVM != nil || weakProjector != nil {
            await Task.yield()
        }
        XCTAssertNil(weakVM, "ThreadsViewModel must deallocate cleanly with zero retain cycles")
        XCTAssertNil(weakProjector, "ThreadsListBackgroundProjector must deallocate cleanly")
    }

    // MARK: - P0-4D: `< Back` Frame-0 Cache Hit & `loadPageIfNeeded` Deduplication

    @MainActor
    func testP0_4D_BackReturnFrameZeroServesCachedSnapshotAndSkipsRedundantHostPageReload() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.p04d.\(UUID().uuidString)")!)
        )
        vm.backReturnSettleDelayNanoseconds = 30_000_000 // 30ms deterministic pop settle window
        let threads = makeLargeThreadSet(count: 600, envID: "env-b16")
        let fetchCount = AtomicInt()
        let fetch: ThreadListPager.Fetch = { _ in
            fetchCount.increment()
            return ThreadPageResult(items: Array(threads.prefix(50)), nextCursor: nil, hasMore: false, totalCount: threads.count)
        }

        vm.noteWorkspaceThreads(threads)
        await vm.waitForBackgroundProjectionIdle()
        await vm.loadPageIfNeeded(fetch: fetch)
        let fetchesAfterInitial = fetchCount.value
        XCTAssertGreaterThan(fetchesAfterInitial, 0)
        _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: threads, machines: [], bots: [], selectedThreadID: nil)
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionOffMainCount, 1)

        // Push ThreadDetail (inactive) -> tap `< Back` Frame 0 BEFORE `setTabActive(true)` runs:
        // resolveRenderSnapshot(active: true) must return cached snapshot in 0ms without launching
        // synchronous or eager projection mid-pop-animation.
        vm.setTabActive(false)
        let frameZeroSnap = vm.resolveRenderSnapshot(
            active: true,
            workspaceThreads: threads,
            machines: [],
            bots: [],
            selectedThreadID: nil
        )
        XCTAssertGreaterThanOrEqual(frameZeroSnap.threads.count, 25)
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 0)

        // Now `.onChange(of: isTabActive)` calls `setTabActive(true)` and `.task(id:)` calls `loadPageIfNeeded`:
        // Because `pageRequestKey` did NOT change while viewing ThreadDetail, zero redundant host fetches run!
        vm.setTabActive(true)
        await vm.loadPageIfNeeded(fetch: fetch)
        XCTAssertEqual(fetchCount.value, fetchesAfterInitial, "< Back with unchanged pageRequestKey must not re-fetch host page")
    }

    // MARK: - C-Gate R1 Regressions (P0-1, P0-2, P1-1, P1-2, P1-4, P1-5)

    @MainActor
    func testCGateR1_P0_1_LargeToSmallFleetTransitionNeverServesStaleLargeProjectedSnapshot() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.r1.p01.\(UUID().uuidString)")!)
        )
        let large = makeLargeThreadSet(count: 400, envID: "env-b16")
        await vm.loadPage { _ in
            ThreadPageResult(items: Array(large.prefix(20)), nextCursor: nil, hasMore: false, totalCount: large.count)
        }
        _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: large, machines: [], bots: [], selectedThreadID: nil)
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertGreaterThan(vm.projectedRenderSnapshot?.threads.count ?? 0, 20)

        // Transition to a small fleet (<= 256 threads): must render small snapshot immediately AND
        // on repeated body calls AND when tab becomes inactive (never resurrecting stale large snapshot).
        let small = Array(large.prefix(3))
        await vm.loadPage { _ in
            ThreadPageResult(items: small, nextCursor: nil, hasMore: false, totalCount: small.count)
        }
        let firstSmall = vm.resolveRenderSnapshot(active: true, workspaceThreads: small, machines: [], bots: [], selectedThreadID: nil)
        let secondSmall = vm.resolveRenderSnapshot(active: true, workspaceThreads: small, machines: [], bots: [], selectedThreadID: nil)
        let frozenSmall = vm.resolveRenderSnapshot(active: false, workspaceThreads: nil, machines: [], bots: [], selectedThreadID: nil)
        XCTAssertEqual(firstSmall.threads.count, 3)
        XCTAssertEqual(secondSmall.threads.count, 3)
        XCTAssertEqual(frozenSmall.threads.count, 3)
    }

    @MainActor
    func testCGateR1_P0_2_FrameZeroInactiveToActiveWithNoPriorSnapshotNeverWedgesProjector() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.r1.p02.\(UUID().uuidString)")!)
        )
        vm.backReturnSettleDelayNanoseconds = 0
        let large = makeLargeThreadSet(count: 400, envID: "env-b16")
        await vm.loadPage { _ in
            ThreadPageResult(items: Array(large.prefix(20)), nextCursor: nil, hasMore: false, totalCount: large.count)
        }
        // Start inactive with NO prior snapshot (e.g., cold launch on Bots tab then switching to Threads).
        vm.setTabActive(false)
        // Frame 0: body evaluates with active == true BEFORE .onChange calls setTabActive(true).
        _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: large, machines: [], bots: [], selectedThreadID: nil)
        XCTAssertEqual(vm.perfBackgroundProjectionCount, 0)

        // Now .onChange calls setTabActive(true) -> deferred request must run off MainActor without wedging!
        vm.setTabActive(true)
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.perfBackgroundProjectionOffMainCount, 1)
        let projected = vm.resolveRenderSnapshot(active: true, workspaceThreads: large, machines: [], bots: [], selectedThreadID: nil)
        XCTAssertGreaterThan(projected.threads.count, 20)
    }

    @MainActor
    func testCGateR1_P1_1_P1_2_LifecycleObservationAndFullMachineAndBotKeyInvalidation() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.r1.p11.\(UUID().uuidString)")!)
        )
        let observedInvalidation = AtomicInt()
        withObservationTracking {
            _ = vm.lifecycleRevision
        } onChange: {
            observedInvalidation.increment()
        }
        let thread = makeLargeThreadSet(count: 1, envID: "env-b16")[0]
        await vm.loadLifecycle(threads: [thread], client: PreviewGoatCoreClient())
        XCTAssertEqual(observedInvalidation.value, 1, "lifecycleRevision must be @Observable so large fleets re-project on lifecycle updates")

        // Machine #2 status change with unchanged count & firstMachineStatus must invalidate projection key.
        let m1 = MachineSummary(id: "env-1", name: "Mac 1", transportLabel: "Relay", status: .online, activeThreadCount: 1, routeKind: .penRelay, hostAddress: "100.64.0.1")
        let m2Online = MachineSummary(id: "env-2", name: "Mac 2", transportLabel: "Relay", status: .online, activeThreadCount: 1, routeKind: .penRelay, hostAddress: "100.64.0.2")
        let m2Offline = MachineSummary(id: "env-2", name: "Mac 2", transportLabel: "Relay", status: .offline, activeThreadCount: 1, routeKind: .penRelay, hostAddress: "100.64.0.2")
        let k1 = vm.makeBackgroundProjectionKey(workspaceThreads: [thread], machines: [m1, m2Online], bots: [], selectedThreadID: nil)
        let k2 = vm.makeBackgroundProjectionKey(workspaceThreads: [thread], machines: [m1, m2Offline], bots: [], selectedThreadID: nil)
        XCTAssertNotEqual(k1, k2, "Machine #2 status change must invalidate ThreadsBackgroundProjectionKey")

        // Bot activeThreadID change with unchanged bots.count must invalidate projection key.
        let b1 = BotRosterItem(id: "bot-1", name: "Goat", roleSummary: "Ops", machineID: "env-1", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil)
        let b2 = BotRosterItem(id: "bot-1", name: "Goat", roleSummary: "Ops", machineID: "env-1", activityState: .working, needsYou: false, unreadCount: 1, activeThreadID: "env-1::thr-bot")
        let kb1 = vm.makeBackgroundProjectionKey(workspaceThreads: [thread], machines: [m1], bots: [b1], selectedThreadID: nil)
        let kb2 = vm.makeBackgroundProjectionKey(workspaceThreads: [thread], machines: [m1], bots: [b2], selectedThreadID: nil)
        XCTAssertNotEqual(kb1, kb2, "Bot activeThreadID/status change must invalidate ThreadsBackgroundProjectionKey")
    }

    @MainActor
    func testCGateR1_P1_4_CancelledLoadPageDoesNotPoisonLastLoadedKey() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b16.r1.p14.\(UUID().uuidString)")!)
        )
        let threads = makeLargeThreadSet(count: 10, envID: "env-b16")
        let fetchCount = AtomicInt()

        let (startedStream, startedCont) = AsyncStream<Void>.makeStream()
        let (releaseStream, releaseCont) = AsyncStream<Void>.makeStream()

        let cancelledTask = Task { @MainActor in
            await vm.loadPage { _ in
                fetchCount.increment()
                if fetchCount.value == 1 {
                    startedCont.yield()
                    startedCont.finish()
                    for await _ in releaseStream {}
                }
                return ThreadPageResult(items: threads, nextCursor: nil, hasMore: false, totalCount: threads.count)
            }
        }
        for await _ in startedStream {}
        cancelledTask.cancel()
        releaseCont.finish()
        await cancelledTask.value

        XCTAssertNil(vm.lastLoadedPageRequestKey, "Cancelled loadPage must not poison lastLoadedPageRequestKey")
        let beforeRetry = fetchCount.value
        await vm.loadPageIfNeeded { _ in
            fetchCount.increment()
            return ThreadPageResult(items: threads, nextCursor: nil, hasMore: false, totalCount: threads.count)
        }
        XCTAssertGreaterThan(fetchCount.value, beforeRetry, "loadPageIfNeeded must still fetch after a cancelled load")
        XCTAssertEqual(vm.pager.threads.count, 10)
    }

    func testCGateR1_P1_5_MemoryTrimPreservesActiveEarlyRPCResponsesAndInProgressUploads() {
        let (client, _) = makeLiveClient(envID: "env-b16")
        client.lock.withLock {
            client.earlyRPCResponses["req-live-1"] = .success(#"{"ok":true}"#)
            client.earlyRPCOrder.append("req-live-1")
            client.uploadedAttachmentsByKey["env-b16::att-active"] = UploadedAttachmentWireMetadata(
                type: "image",
                id: "att-active",
                name: "shot.png",
                mimeType: "image/png",
                sizeBytes: 2048,
                blob: nil
            )
        }
        _ = client.trimMemoryForSystemWarning()
        let (hasEarlyRPC, hasUpload) = client.lock.withLock {
            (client.earlyRPCResponses["req-live-1"] != nil, client.uploadedAttachmentsByKey["env-b16::att-active"] != nil)
        }
        XCTAssertTrue(hasEarlyRPC, "Memory trim must never drop active earlyRPCResponses")
        XCTAssertTrue(hasUpload, "Memory trim must preserve active uploadedAttachmentsByKey when count <= 64")
    }

    @MainActor
    func testLiveSoakP0_GoatAppRootViewInitIsLazyAndDoesNotLeakThrowawayWorkspaces() {
        let before = GoatAppRootView.rootContainerCreationCountForTesting
        for _ in 0..<50 {
            _ = GoatAppRootView(client: PreviewGoatCoreClient(), identity: .preview)
        }
        XCTAssertEqual(
            GoatAppRootView.rootContainerCreationCountForTesting,
            before,
            "GoatAppRootView.init must use lazy @StateObject autoclosure so WindowGroup re-evaluations allocate 0 throwaway WorkspaceViewModels"
        )
    }

    @MainActor
    func testLiveSoakP0_LiveSurfaceDestinationsRegisterDoesNotCreateNavigatorRetainCycle() {
        weak var weakNavigator: GoatNavigator?
        do {
            let navigator = GoatNavigator(registry: GoatDestinationRegistry())
            weakNavigator = navigator
            LiveSurfaceDestinations.register(
                into: navigator.registry,
                navigator: navigator,
                clients: LiveSurfaceClients.previewDemo
            )
            XCTAssertTrue(navigator.canOpen(.threadDevicePreview))
            XCTAssertTrue(navigator.canOpen(.threadBrowserPreview))
            XCTAssertNotNil(weakNavigator)
        }
        XCTAssertNil(weakNavigator, "LiveSurfaceDestinations.register must capture navigator weakly so GoatNavigator deallocates cleanly")
    }
}
