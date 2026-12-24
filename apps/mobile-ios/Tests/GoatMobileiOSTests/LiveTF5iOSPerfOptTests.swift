import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Deterministic RN-Parity Performance & 19-Machine Speed Optimization invariant suite (TF5).
/// Zero wall-clock `Date()` / `ContinuousClock` timing assertions: every assertion checks exact
/// parse counts, FFI/SQLite call counts, notification coalescing counts, and cache/bound invariants.
final class LiveTF5iOSPerfOptTests: XCTestCase {
    // MARK: - Helpers

    private final class CountingPerfBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _queryShellCardsCalls = 0
        private var _shellSummaryCalls = 0
        private var _listOutboxCalls = 0
        private var _rpcCountsByMethod: [String: Int] = [:]
        private var _capturedRPCRequests: [(environmentID: String, method: String, requestID: String)] = []
        private var _inboundHandler: (@Sendable (String, String, String) -> Void)?
        private var _wakeCallbacks: [UInt64: @Sendable () -> Void] = [:]
        private var _nextWakeToken: UInt64 = 1
        private var _queuedBatches: [[NativeClientChange]] = []

        var queryShellCardsCalls: Int { lock.withLock { _queryShellCardsCalls } }
        var shellSummaryCalls: Int { lock.withLock { _shellSummaryCalls } }
        var listOutboxCalls: Int { lock.withLock { _listOutboxCalls } }
        func rpcCalls(for method: String) -> Int { lock.withLock { _rpcCountsByMethod[method] ?? 0 } }
        var capturedRPCRequests: [(environmentID: String, method: String, requestID: String)] {
            lock.withLock { _capturedRPCRequests }
        }

        func resetCounts() {
            lock.withLock {
                _queryShellCardsCalls = 0
                _shellSummaryCalls = 0
                _listOutboxCalls = 0
                _rpcCountsByMethod.removeAll()
                _capturedRPCRequests.removeAll()
            }
        }

        func deliverInbound(environmentID: String, socketID: String, rawJSON: String) {
            let handler = lock.withLock { _inboundHandler }
            handler?(environmentID, socketID, rawJSON)
        }

        func enqueueChangeBatch(_ changes: [NativeClientChange]) {
            let callbacks = lock.withLock { () -> [@Sendable () -> Void] in
                _queuedBatches.append(changes)
                return Array(_wakeCallbacks.values)
            }
            for cb in callbacks { cb() }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 {
            lock.withLock {
                let token = _nextWakeToken
                _nextWakeToken &+= 1
                _wakeCallbacks[token] = onWake
                return token
            }
        }
        func unsubscribeWake(token: UInt64) {
            lock.withLock { _ = _wakeCallbacks.removeValue(forKey: token) }
        }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch {
            let next: [NativeClientChange]? = lock.withLock {
                guard !_queuedBatches.isEmpty else { return nil }
                return _queuedBatches.removeFirst()
            }
            if let next {
                let hasMore = lock.withLock { !_queuedBatches.isEmpty }
                return NativeChangeBatch(changes: next, hasMore: hasMore)
            }
            return inner.drainChanges(maxItems: maxItems)
        }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            let reqID = try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
            lock.withLock {
                _rpcCountsByMethod[method, default: 0] += 1
                _capturedRPCRequests.append((environmentID: environmentID, method: method, requestID: reqID))
            }
            if method == "thread_pull_request" {
                enqueueChangeBatch([.rpcResponseReceived(
                    environmentID: environmentID,
                    requestID: reqID,
                    ok: true,
                    resultJSON: #"{"pullRequests":[]}"#,
                    errorCode: nil,
                    errorMessage: nil
                )])
            }
            return reqID
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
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
            lock.withLock { _queryShellCardsCalls += 1 }
            return try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func shellSummary() -> NativeShellSummaryRecord? {
            lock.withLock { _shellSummaryCalls += 1 }
            return inner.shellSummary()
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            lock.withLock { _listOutboxCalls += 1 }
            return try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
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
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            lock.withLock { _inboundHandler = handler }
            inner.setInboundFrameHandler(handler)
        }
        func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
            try await inner.penHttpRequest(request: request)
        }
    }

    private final class CountingPinStore: BotPinStore, @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [String: [String]] = [:]
        private var _readCount = 0

        var readCount: Int { lock.withLock { _readCount } }

        func pinnedIDs(for computerID: String) -> [String]? {
            lock.withLock {
                _readCount += 1
                return stored[computerID]
            }
        }

        func setPinnedIDs(_ ids: [String], for computerID: String) {
            lock.withLock { stored[computerID] = ids }
        }
    }

    // MARK: - 19-Machine Fixture Builder

    private func make19MachineClient() -> (LiveGoatCoreClient, CountingPerfBridge, [String]) {
        let bridge = CountingPerfBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        var records: [PersistedPairedMachineRecord] = []
        var envIDs: [String] = []
        for idx in 1...19 {
            let envID = "env-\(idx)"
            envIDs.append(envID)
            records.append(
                PersistedPairedMachineRecord(
                    environmentID: envID,
                    nodeID: "node-\(idx)",
                    displayName: "Machine \(idx)",
                    remoteNoisePubB64: "pub-\(idx)",
                    relays: ["wss://relay.example"],
                    direct: [],
                    hostAddress: "10.0.0.\(idx)",
                    routeKindRaw: ConnectionRouteKind.penRelay.rawValue
                )
            )
        }
        store.savePairedMachines(records)
        store.saveActiveMachineID(envIDs[0])

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        // Mark all 19 machines online with attached sockets and populate 19 bots + 500 threads.
        for (i, envID) in envIDs.enumerated() {
            let socketID = "sock-\(i + 1)"
            client.lock.withLock {
                client.socketIDByEnv[envID] = socketID
                client.connectionStatusByEnv[envID] = .online
            }
            let botRole = (i == 0) ? "main" : "member"
            let botID = (i == 0) ? "bot-main" : "bot-\(i + 1)"
            let botFrame = """
            {"type":"bot_changed","bot":{"botId":"\(botID)","name":"Bot \(i + 1)","role":"\(botRole)","purpose":"Helper \(i + 1)","sessionThreadId":"thr-bot-\(i + 1)"}}
            """
            bridge.deliverInbound(environmentID: envID, socketID: socketID, rawJSON: botFrame)
        }

        // Distribute 500 distinct threads across the 19 machines (~26-27 per machine) via cards_changed frames.
        var nextGlobalIdx = 0
        for machineIdx in 0..<19 {
            let envID = envIDs[machineIdx]
            let socketID = "sock-\(machineIdx + 1)"
            let count = (machineIdx < 6) ? 27 : 26
            var cards: [[String: Any]] = []
            cards.reserveCapacity(count)
            for j in 0..<count {
                let globalIdx = nextGlobalIdx
                nextGlobalIdx += 1
                cards.append([
                    "id": "thr-\(globalIdx)",
                    "title": "Thread \(globalIdx)",
                    "status": (j == 0) ? "working" : "ready",
                    "updatedAt": "2026-12-20T10:00:\(String(format: "%02d", globalIdx % 60))Z",
                    "appliedSeq": 1,
                ])
            }
            let frameJSON = LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards])
            bridge.deliverInbound(environmentID: envID, socketID: socketID, rawJSON: frameJSON)
        }
        return (client, bridge, envIDs)
    }

    // MARK: - 1. 19 Machines × 500 Threads Zero Redundant JSON/SQLite & Drain Coalescing

    func test19Machines500ThreadsIncrementalSnapshotSkipsRedundantSQLiteAndBotJSONParsing() async throws {
        let (client, bridge, envIDs) = make19MachineClient()
        bridge.resetCounts()

        // First snapshot parses the 19 bot profiles once, skips SQLite queryShellCards & shellSummary.
        LiveGoatCoreClientProjections.resetBotJSONParseCountForTesting()
        let snap1 = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap1.machines.count, 19)
        XCTAssertEqual(snap1.threads.count, 500)
        XCTAssertEqual(snap1.bots.count, 19)
        XCTAssertEqual(bridge.queryShellCardsCalls, 0, "Should skip bridge.queryShellCards when live threads exist")
        XCTAssertEqual(bridge.shellSummaryCalls, 0, "Should skip bridge.shellSummary when all 19 machines are online")
        XCTAssertEqual(LiveGoatCoreClientProjections.botJSONParseCount, 19, "Should parse each of the 19 bot profiles once")

        // Subsequent incremental card updates & 10 workspace snapshots must perform ZERO bot JSON re-parses
        // and ZERO redundant SQLite shellCard / shellSummary queries.
        LiveGoatCoreClientProjections.resetBotJSONParseCountForTesting()
        bridge.resetCounts()
        for step in 0..<10 {
            let envID = envIDs[step % envIDs.count]
            let socketID = "sock-\((step % envIDs.count) + 1)"
            let machineIdx = step % envIDs.count
            let targetIdx = machineIdx * 26 + min(machineIdx, 6)
            let cardFrame = LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-\(targetIdx)",
                    "title": "Thread \(targetIdx) updated \(step)",
                    "status": "working",
                    "updatedAt": "2026-12-20T10:05:\(String(format: "%02d", step))Z",
                    "appliedSeq": step + 2,
                ],
            ])
            bridge.deliverInbound(environmentID: envID, socketID: socketID, rawJSON: cardFrame)
            let snap = try await client.loadWorkspaceSnapshot()
            XCTAssertEqual(snap.threads.count, 500)
            XCTAssertEqual(snap.bots.count, 19)
        }
        XCTAssertEqual(LiveGoatCoreClientProjections.botJSONParseCount, 0, "Incremental card updates must never re-parse unchanged bot JSON")
        XCTAssertEqual(bridge.queryShellCardsCalls, 0)
        XCTAssertEqual(bridge.shellSummaryCalls, 0)
    }

    func testDrainLoopCoalescesBurstWorkspaceNotificationsIntoSinglePost() async {
        let (client, bridge, _) = make19MachineClient()
        // No burst window, so only the drain batch itself can merge the 40 changes. Flush what the setup scheduled.
        client.workspaceBurstCoalesceNanoseconds = 0
        client.notifyWorkspaceChanged()
        let beforeCount = client.lock.withLock { client.perfWorkspaceNotificationCount }
        let burst: [NativeClientChange] = (1...40).map { .workspaceSnapshotChanged(revision: UInt64($0)) }
        bridge.enqueueChangeBatch(burst)
        await client.waitForDrainIdle()
        let afterCount = client.lock.withLock { client.perfWorkspaceNotificationCount }
        XCTAssertEqual(afterCount - beforeCount, 1, "40 workspaceSnapshotChanged changes in one drain batch must coalesce into 1 notification")
    }

    func testLoadThreadListLifecycleSkipsRepeatedEmptyOutboxSQLiteQueriesAcross19Machines() async throws {
        let (client, bridge, envIDs) = make19MachineClient()
        bridge.resetCounts()
        let threadIDs = (0..<50).map { HostScopedThreadID.format(environmentID: envIDs[$0 % 19], threadID: "thr-\($0)") }

        _ = try await client.loadThreadListLifecycle(threadIDs: threadIDs)
        XCTAssertEqual(bridge.listOutboxCalls, 19, "First lifecycle check queries each of the 19 machines once")

        // Next 5 lifecycle ticks must hit the confirmed-empty cache (0 SQLite outbox queries).
        bridge.resetCounts()
        for _ in 0..<5 {
            _ = try await client.loadThreadListLifecycle(threadIDs: threadIDs)
        }
        XCTAssertEqual(bridge.listOutboxCalls, 0, "Confirmed-empty outbox environments must not be re-queried on every workspace tick")

        // An outboxChanged event invalidates only that machine so the next call re-checks strictly 1 env.
        bridge.enqueueChangeBatch([.outboxChanged(environmentID: envIDs[0], scopeID: "")])
        await client.waitForDrainIdle()
        _ = try await client.loadThreadListLifecycle(threadIDs: threadIDs)
        XCTAssertEqual(bridge.listOutboxCalls, 1, "Invalidating one environment must only re-query that single environment")
    }

    // MARK: - 2. WorkspaceViewModel Snapshot Equality Short-Circuit

    @MainActor
    func testWorkspaceViewModelSkipsIdenticalSnapshotReapplication() async {
        let (client, _, _) = make19MachineClient()
        let vm = WorkspaceViewModel(client: client)

        await vm.refresh()
        XCTAssertEqual(vm.perfSnapshotApplyCount, 1)
        XCTAssertEqual(vm.perfSnapshotSkippedIdenticalCount, 0)

        await vm.refresh()
        await vm.refresh()
        XCTAssertEqual(vm.perfSnapshotApplyCount, 1, "Identical snapshot must not re-mutate loadState")
        XCTAssertEqual(vm.perfSnapshotSkippedIdenticalCount, 2)
    }

    // MARK: - 3. ThreadsViewModel Caching, Quiet-Shell Protection, Hidden-Tab Gating & PR Reuse

    @MainActor
    func testThreadsViewModelCachesLayoutAndProjectOptionsAcrossRepeatedReads() {
        let vm = ThreadsViewModel(now: { Date(timeIntervalSince1970: 1_700_000_000) })
        var threads: [ThreadSummary] = []
        threads.reserveCapacity(500)
        for i in 0..<500 {
            let envIdx = i % 19
            let projIdx = i % 5
            let runState: ThreadRunState = (i == 0) ? .running : .idle
            let status: ThreadListStatus = (i == 0) ? .working : .ready
            let updatedAt = Date(timeIntervalSince1970: 1_700_000_000 - Double(i))
            threads.append(ThreadSummary(
                id: "env-\(envIdx)::thr-\(i)",
                title: "Thread \(i)",
                projectName: "proj-\(projIdx)",
                machineName: "Mac \(envIdx)",
                previewText: "Preview \(i)",
                runState: runState,
                unreadCount: i < 3 ? 1 : 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "env-\(envIdx)",
                status: status,
                projectID: "proj-\(projIdx)",
                projectTitle: "Project \(projIdx)",
                updatedAt: updatedAt
            ))
        }

        _ = vm.projectOptions(from: threads)
        _ = vm.layout(threads: threads, selectedThreadID: nil)
        XCTAssertEqual(vm.perfProjectOptionsComputeCount, 1)
        XCTAssertEqual(vm.perfLayoutComputeCount, 1)

        // Calling layout + canMarkAllRead + canClearRead + projectOptions repeatedly must hit cache (0 recomputes).
        for _ in 0..<10 {
            _ = vm.projectOptions(from: threads)
            _ = vm.layout(threads: threads, selectedThreadID: nil)
            _ = vm.canMarkAllRead(threads: threads)
            _ = vm.canClearRead(threads: threads)
        }
        XCTAssertEqual(vm.perfProjectOptionsComputeCount, 1)
        XCTAssertEqual(vm.perfLayoutComputeCount, 1)
    }

    @MainActor
    func testThreadsViewModelQuietShellAndHiddenTabCoalescing() async {
        let vm = ThreadsViewModel()
        let baseDate = Date(timeIntervalSince1970: 1_700_000_000)
        let runningThread = ThreadSummary(
            id: "m1::t1", title: "Streaming", projectName: "p1", machineName: "M1",
            previewText: "Chunk 1", runState: .running, unreadCount: 0,
            isPinned: false, isArchived: false, isOwnedAgent: true, machineID: "m1",
            status: .working, updatedAt: baseDate
        )
        let snap1 = WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: nil, machines: [], bots: [],
            threads: [runningThread], inboxItems: [], librarySections: []
        )
        vm.noteWorkspace(snap1)
        let revAfterInit = vm.hostRevision
        XCTAssertEqual(revAfterInit, 1)

        // Pure streaming heartbeat tick (only updatedAt & previewText changed on a running thread) must NOT bump hostRevision.
        let streamingTick = ThreadSummary(
            id: "m1::t1", title: "Streaming", projectName: "p1", machineName: "M1",
            previewText: "Chunk 2 with more tokens...", runState: .running, unreadCount: 0,
            isPinned: false, isArchived: false, isOwnedAgent: true, machineID: "m1",
            status: .working, updatedAt: baseDate.addingTimeInterval(5)
        )
        let snap2 = WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: nil, machines: [], bots: [],
            threads: [streamingTick], inboxItems: [], librarySections: []
        )
        vm.noteWorkspace(snap2)
        XCTAssertEqual(vm.hostRevision, revAfterInit, "Streaming updatedAt/previewText tick must not trigger host page reload")

        // While tab is hidden, background signals and structural updates must NOT bump tokens until tab becomes active.
        vm.setTabActive(false)
        let lifecycleBefore = vm.liveLifecycleToken
        let terminalsBefore = vm.terminalsRevision
        for _ in 0..<15 {
            vm.noteLiveWorkspaceSignal()
            vm.noteTerminalsChanged()
        }
        let finishedThread = ThreadSummary(
            id: "m1::t1", title: "Streaming", projectName: "p1", machineName: "M1",
            previewText: "Done", runState: .idle, unreadCount: 1,
            isPinned: false, isArchived: false, isOwnedAgent: true, machineID: "m1",
            status: .ready, updatedAt: baseDate.addingTimeInterval(10)
        )
        vm.noteWorkspace(WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: nil, machines: [], bots: [],
            threads: [finishedThread], inboxItems: [], librarySections: []
        ))
        XCTAssertEqual(vm.hostRevision, revAfterInit, "Hidden tab must defer hostRevision bumps")
        XCTAssertEqual(vm.liveLifecycleToken, lifecycleBefore, "Hidden tab must defer lifecycle token bumps")
        XCTAssertEqual(vm.terminalsRevision, terminalsBefore, "Hidden tab must defer terminal token bumps")

        // Activating the tab flushes exactly 1 coalesced bump each.
        vm.setTabActive(true)
        XCTAssertEqual(vm.hostRevision, revAfterInit + 1)
        XCTAssertEqual(vm.liveLifecycleToken, lifecycleBefore + 1)
        XCTAssertEqual(vm.terminalsRevision, terminalsBefore + 1)

        // PR link lookups cap at 24 and reuse cached entries without re-fetching when rowDataToken is unchanged.
        let (prClient, prBridge, envIDs) = make19MachineClient()
        prBridge.resetCounts()
        let manyThreads: [ThreadSummary] = (0..<40).map { i in
            ThreadSummary(
                id: "\(envIDs[i % 19])::thr-\(i)", title: "T\(i)", projectName: "p", machineName: "M\(i % 19)",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
                isArchived: false, isOwnedAgent: true, machineID: envIDs[i % 19], status: .ready,
                updatedAt: baseDate.addingTimeInterval(Double(i))
            )
        }
        await vm.loadLinkedPullRequests(threads: manyThreads, client: prClient)
        XCTAssertEqual(prBridge.rpcCalls(for: "thread_pull_request"), 24)
        await vm.loadLinkedPullRequests(threads: manyThreads, client: prClient)
        XCTAssertEqual(prBridge.rpcCalls(for: "thread_pull_request"), 24, "Unchanged threads with same rowDataToken must not re-fetch PR RPCs")
    }

    // MARK: - 4. ThreadDetail Streaming Isolation & O(1) Markdown Caches

    @MainActor
    func testThreadDetailStreamingDeltasIsolateTailAndAvoidFeedRecompute() {
        let baseDate = Date(timeIntervalSince1970: 1_700_000_000)
        var messages: [ThreadMessageItem] = []
        messages.reserveCapacity(120)
        for idx in 0..<120 {
            let isUser = (idx % 2 == 0)
            let stamp = baseDate.addingTimeInterval(Double(idx))
            messages.append(ThreadMessageItem(
                id: "msg-\(idx)",
                role: isUser ? .user : .assistant,
                authorLabel: isUser ? "You" : "Assistant",
                body: "Historical message **\(idx)** with `code_\(idx)`",
                timestampLabel: "10:00",
                isStreaming: false,
                createdAt: stamp,
                updatedAt: stamp
            ))
        }
        let summary = ThreadSummary(
            id: "m1::t1", title: "Long Thread", projectName: "goat", machineName: "M1",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false,
            isArchived: false, isOwnedAgent: true, machineID: "m1", status: .working,
            updatedAt: baseDate
        )
        let detail = ThreadDetailSnapshot(
            summary: summary,
            messages: messages,
            activeModelLabel: "Gemini",
            composerConfig: ComposerConfiguration(),
            availableModels: [],
            outboxEntries: [],
            isStreamingActive: true
        )
        let vm = ThreadDetailViewModel(threadID: "m1::t1", machineID: "m1", client: PreviewGoatCoreClient())
        vm.loadState = .loaded(detail)

        // First streaming delta creates the single streaming-tail row once.
        vm.applyStreamingDelta("Hello ", offsetUTF16: 0, itemID: "item-1")
        let mutationsAfterStart = vm.perfLoadStateMutationCount
        guard let loadedDetail = vm.feedDetail else {
            return XCTFail("Expected loaded feedDetail")
        }
        let resolved1 = vm.feedState.resolved(for: loadedDetail)
        _ = vm.feedState.rows(for: resolved1)
        XCTAssertEqual(vm.feedState.perfResolveCount, 1)
        XCTAssertEqual(vm.feedState.perfRowsComputeCount, 1)

        // 50 subsequent token chunks must ONLY update `streamingTail` with 0 `loadState` mutations
        // and 0 feed resolve/row recomputations.
        var offset: UInt64 = 6
        for chunkIdx in 0..<50 {
            let chunk = "token\(chunkIdx) "
            vm.applyStreamingDelta(chunk, offsetUTF16: offset, itemID: "item-1")
            offset += UInt64(chunk.utf16.count)
            if let currentDetail = vm.feedDetail {
                let res = vm.feedState.resolved(for: currentDetail)
                _ = vm.feedState.rows(for: res)
            }
        }
        XCTAssertEqual(vm.perfLoadStateMutationCount, mutationsAfterStart, "Streaming deltas must not mutate loadState")
        XCTAssertEqual(vm.feedState.perfResolveCount, 1, "Streaming deltas must not re-resolve feed source")
        XCTAssertEqual(vm.feedState.perfRowsComputeCount, 1, "Streaming deltas must not recompute LazyVStack rows")
        XCTAssertTrue(vm.streamingTail.text.contains("token49"))

        // Settled historical message views remain Equatable-equal so SwiftUI skips body re-diffing.
        let settledCardA = ThreadMessageCardView(
            message: messages[0], streamingTail: nil, askDraftText: .constant(""),
            onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in }
        )
        let settledCardB = ThreadMessageCardView(
            message: messages[0], streamingTail: nil, askDraftText: .constant(""),
            onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in }
        )
        XCTAssertEqual(settledCardA, settledCardB)
    }

    // MARK: - 5. BotsViewModel O(N) Projection Caching & Bounded Volatile Caches

    @MainActor
    func testBotsViewModelCachesProjectionAndPinStoreReadsAcross19Machines() {
        let pinStore = CountingPinStore()
        let vm = BotsViewModel(pinStore: pinStore, computerID: "env-1")
        let bots: [BotRosterItem] = (0..<25).map { i in
            BotRosterItem(
                id: i == 0 ? "bot-main" : "bot-\(i)",
                name: "Bot \(i)",
                roleSummary: "Role \(i)",
                machineID: "env-\((i % 19) + 1)",
                activityState: i == 1 ? .working : .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: nil,
                isOwnedAgent: true,
                ownedAskCount: 0,
                workingStartedAt: i == 1 ? Date(timeIntervalSince1970: 1_700_000_000) : nil,
                latestAnswerExcerpt: "**Summary** for `bot-\(i)`"
            )
        }

        let first = vm.rosterProjection(for: bots)
        XCTAssertEqual(first.botsByID.count, 25)
        XCTAssertTrue(first.hasWorkingBot)
        XCTAssertEqual(vm.perfProjectionComputeCount, 1)
        XCTAssertEqual(pinStore.readCount, 1)

        // Repeated reads on identical bots must perform 0 recomputations and 0 UserDefaults/pinStore reads.
        for _ in 0..<20 {
            let next = vm.rosterProjection(for: bots)
            XCTAssertEqual(next, first)
            _ = vm.sections(for: bots)
        }
        XCTAssertEqual(vm.perfProjectionComputeCount, 1)
        XCTAssertEqual(pinStore.readCount, 1)

        // O(1) machine-name status resolution matches O(M) array lookup identically.
        let machines = (1...19).map {
            MachineSummary(id: "env-\($0)", name: "Machine \($0)", transportLabel: "pen", status: .online, activeThreadCount: 1)
        }
        let namesByID = Dictionary(uniqueKeysWithValues: machines.map { ($0.id, $0.name) })
        let now = Date(timeIntervalSince1970: 1_700_000_300)
        for bot in bots {
            let slow = BotStatusLine.resolve(bot, isMain: bot.id == "bot-main", now: now, machines: machines)
            let fast = BotStatusLine.resolve(bot, isMain: bot.id == "bot-main", now: now, machineNamesByID: namesByID)
            XCTAssertEqual(fast, slow)
        }
    }

    func testVolatileCachesAreStrictlyBoundedAndClearedByTrimMemory() async throws {
        // 1. LiveFileTreeCache respects maxScopes bound and clears on trimMemory().
        let treeCache = LiveFileTreeCache(maxScopes: 4)
        for i in 0..<10 {
            _ = treeCache.storeListing(
                scopeKey: LiveFileTreeCache.scopeKey(environmentID: "env-1", cwd: "/repo/\(i)", rawThreadID: nil),
                dirPath: "",
                entries: [],
                serverRevision: UInt64(i + 1)
            )
        }
        XCTAssertEqual(treeCache.cachedScopeCount, 4)
        treeCache.trimMemory()
        XCTAssertEqual(treeCache.cachedScopeCount, 0)

        // 2. Markdown & BotStatusLine caches trim cleanly via LiveGoatCoreClient.clearVolatileCache().
        ThreadInlineMarkdownRenderer.resetAttributedCacheForTesting()
        InlineMarkdownParser.resetCacheForTesting()
        MarkdownBlockParser.resetCacheForTesting()
        BotStatusLinePlainLineCache.clear()

        _ = ThreadInlineMarkdownRenderer.attributedString(for: "**bold** `code`", palette: .light)
        _ = MarkdownBlockParser.parseCached("# Heading\n\nParagraph")
        _ = goatBotPlainLine("**Plain** line `excerpt`")
        XCTAssertGreaterThan(ThreadInlineMarkdownRenderer.attributedCacheStats().count, 0)
        XCTAssertGreaterThan(InlineMarkdownParser.cacheStats().count, 0)
        XCTAssertGreaterThan(MarkdownBlockParser.cacheStats().count, 0)
        XCTAssertGreaterThan(BotStatusLinePlainLineCache.count, 0)

        let (client, _, _) = make19MachineClient()
        _ = try await client.clearVolatileCache()
        XCTAssertEqual(ThreadInlineMarkdownRenderer.attributedCacheStats().count, 0)
        XCTAssertEqual(InlineMarkdownParser.cacheStats().count, 0)
        XCTAssertEqual(MarkdownBlockParser.cacheStats().count, 0)
        XCTAssertEqual(BotStatusLinePlainLineCache.count, 0)
    }

    // MARK: - 7. C-Gate R1 Regressions (Non-Blocking Bot Grace, Outbox Generation ABA, Bot Markdown Ink)

    func testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow() async throws {
        let bridge = CountingPerfBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let envID = "env-slow-wan"
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-slow-wan",
                displayName: "Slow WAN Mac",
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.99",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        client.lock.withLock {
            client.socketIDByEnv[envID] = "sock-slow-wan"
            client.connectionStatusByEnv[envID] = .online
            client.botHydrationGraceNanoseconds = 10_000_000
        }
        // Advertise a remote Pool Hub so `loadWorkspaceSnapshot()` dispatches a valid Pen-safe
        // `list_bots { "machine": ... }` RPC (local `list_bots {}` is LocalUiOnly per Build 11 P1-1).
        client.frames.handleInboundFrame(
            environmentID: envID,
            socketID: "sock-slow-wan",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "host_status",
                "poolOwner": [
                    "v": 1,
                    "phase": "ready",
                    "nodeId": "node-remote-pool-hub",
                    "generation": 1,
                    "rosterRevision": 1,
                ],
                "poolMain": [
                    "nodeId": "node-remote-pool-hub",
                    "botId": "bot-wan",
                ],
            ]),
            machineNameLookup: { _ in "Slow WAN Mac" }
        )

        // `CountingPerfBridge` does NOT auto-reply to `list_bots`, simulating a stalled 3s WAN RPC.
        // With the SingleShotSignal race, `loadWorkspaceSnapshot()` MUST return while `list_bots` is still pending.
        let snapBeforeReply = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(snapBeforeReply.bots.isEmpty, "Initial snapshot returns promptly while slow list_bots is still in flight")
        // On a busy Mac the snapshot can return before the background task has sent its request and noted that it waits for the answer.
        func isWaiting() -> Bool {
            let sent = bridge.capturedRPCRequests.filter { $0.method == "list_bots" }.map(\.requestID)
            return client.lock.withLock { sent.contains { client.pendingRPCs[$0] != nil } }
        }
        // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
        for _ in 0..<1_000 where !isWaiting() { try await Task.sleep(for: .milliseconds(10)) }
        let listBotsReqs = bridge.capturedRPCRequests.filter { $0.method == "list_bots" }
        XCTAssertEqual(listBotsReqs.count, 1, "Background remote Pool Hub list_bots RPC must have been dispatched")
        let listBotsRequestID = try XCTUnwrap(listBotsReqs.first).requestID
        let pendingStillInFlight = client.lock.withLock { client.pendingRPCs[listBotsRequestID] != nil }
        XCTAssertTrue(
            pendingStillInFlight,
            "loadWorkspaceSnapshot must return BEFORE the 3s list_bots RPC times out or completes"
        )

        // When the stalled RPC eventually responds in the background, it updates the cache and notifies workspace.
        let notifBefore = client.lock.withLock { client.perfWorkspaceNotificationCount }
        let workspaceNotified = XCTNSNotificationExpectation(name: .goatLiveWorkspaceDidChange)
        // The notification names no sender, so one from a client of another test does not count.
        workspaceNotified.handler = { [client] _ in client.lock.withLock { client.perfWorkspaceNotificationCount } > notifBefore }
        bridge.enqueueChangeBatch([.rpcResponseReceived(
            environmentID: envID,
            requestID: listBotsRequestID,
            ok: true,
            resultJSON: #"{"bots":[{"botId":"bot-wan","name":"WAN Bot","role":"main","purpose":"Remote"}]}"#,
            errorCode: nil,
            errorMessage: nil
        )])
        await fulfillment(of: [workspaceNotified], timeout: 2.0)
        let notifAfter = client.lock.withLock { client.perfWorkspaceNotificationCount }
        XCTAssertGreaterThan(notifAfter, notifBefore, "Late background bot hydration must post workspace notification")
        let snapAfterReply = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snapAfterReply.bots.map(\.id), ["bot-wan"])
    }

    func testOutboxGenerationPreventsABARaceAndInvalidatesOnNewThreadEnqueue() async throws {
        let (client, bridge, envIDs) = make19MachineClient()
        let envID = envIDs[0]
        let threadIDs = [HostScopedThreadID.format(environmentID: envID, threadID: "thr-0")]

        // Confirm all 19 machines empty.
        bridge.resetCounts()
        _ = try await client.loadThreadListLifecycle(threadIDs: threadIDs)
        XCTAssertEqual(bridge.listOutboxCalls, 19)

        // Offline new-thread enqueue must invalidate `outboxEmptyConfirmedEnvs` for that environment.
        client.lock.withLock {
            client.socketIDByEnv.removeValue(forKey: envID)
            client.connectionStatusByEnv[envID] = .offline
        }
        _ = try await client.enqueueNewThread(
            NewTaskEnqueueRequest(
                threadId: "thr-offline-new",
                commandId: "cmd-offline-1",
                messageId: "msg-offline-1",
                createdAt: Date(timeIntervalSince1970: 1_700_000_000),
                environmentId: envID,
                projectId: "proj-1",
                cwd: "/tmp/repo",
                workspace: NewTaskWorkspaceSelection(mode: .local),
                currentCheckoutBranch: nil,
                configuration: ComposerConfiguration(),
                text: "Start offline task",
                attachments: []
            )
        )

        bridge.resetCounts()
        let lifecycle = try await client.loadThreadListLifecycle(
            threadIDs: [HostScopedThreadID.format(environmentID: envID, threadID: "thr-offline-new")]
        )
        XCTAssertEqual(bridge.listOutboxCalls, 1, "Offline new-thread enqueue must invalidate outbox cache for that environment")
        let scopedNew = HostScopedThreadID.format(environmentID: envID, threadID: "thr-offline-new")
        XCTAssertEqual(lifecycle.lifecycles[scopedNew]?.hasQueuedSend, true)

        // Monotonic generation check: invalidating increments generation even across multiple invalidations.
        let gen1 = client.lock.withLock { client.outboxGenerationByEnv[envID] ?? 0 }
        client.invalidateOutboxEmptyCache(for: envID)
        let gen2 = client.lock.withLock { client.outboxGenerationByEnv[envID] ?? 0 }
        XCTAssertGreaterThan(gen2, gen1)
    }

    func testGoatBotInlineMarkdownPreservesHeadingBlockquoteAndCustomInkAttributes() {
        ThreadInlineMarkdownRenderer.resetAttributedCacheForTesting()
        let headingFont: Font = .title3.weight(.semibold)
        let customInk = Color.orange
        let headingAttr = goatBotInlineMarkdown("Hello", palette: .light, baseFont: headingFont, baseColor: customInk)
        let bodyAttr = goatBotInlineMarkdown("Hello", palette: .light, baseFont: .callout, baseColor: GoatColorPalette.light.foreground.color)
        let quoteAttr = goatBotInlineMarkdown(
            "Hello",
            palette: .light,
            baseFont: .callout.italic(),
            baseColor: GoatColorPalette.light.foregroundMuted.color
        )

        let headingRun = headingAttr.runs.first
        let bodyRun = bodyAttr.runs.first
        let quoteRun = quoteAttr.runs.first
        XCTAssertEqual(headingRun?.font, headingFont)
        XCTAssertEqual(headingRun?.foregroundColor, customInk)
        XCTAssertEqual(bodyRun?.font, .callout)
        XCTAssertEqual(quoteRun?.font, .callout.italic())
        XCTAssertEqual(quoteRun?.foregroundColor, GoatColorPalette.light.foregroundMuted.color)
        XCTAssertNotEqual(headingRun?.font, bodyRun?.font)
        XCTAssertNotEqual(headingRun?.foregroundColor, bodyRun?.foregroundColor)
    }
}
