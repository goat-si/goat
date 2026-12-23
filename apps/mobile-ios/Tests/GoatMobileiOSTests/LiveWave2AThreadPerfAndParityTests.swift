import Foundation
import Observation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first deterministic verification suite for Wave 2-A:
/// - iOS-TF5-A parity (pending outbox drain observation, remote streaming delta handling,
///   Thread Detail message actions/footer, queued messages, slash commands & mentions)
/// - iOS-Perf-D 120Hz fixes (`RN-vs-Native-Perf-Audit-R1`)
final class LiveWave2AThreadPerfAndParityTests: XCTestCase {
    // MARK: - Helpers

    private static var repoRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
    }

    private func sourceText(_ relativePath: String) throws -> String {
        let url = Self.repoRoot.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    private final class Wave2ATestBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _activeMarkdownByKey: [String: String] = [:]
        private var _rpcParamsByMethod: [String: [String]] = [:]
        private var _rpcResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, json: String?, error: String?))?
        private var _wakeCallbacks: [UInt64: @Sendable () -> Void] = [:]
        private var _nextWakeToken: UInt64 = 1
        private var _queuedBatches: [[NativeClientChange]] = []
        private var _inboundHandler: (@Sendable (String, String, String) -> Void)?
        private var _penHttpUploadHandler: (@Sendable (PenHttpUploadRequest) -> PenHttpUploadResponse)?
        private var _penHttpFetchHandler: (@Sendable (PenHttpRequest) -> PenHttpBinaryResponse)?
        private var _enqueuedAttachmentPathsByEntryID: [String: [String]] = [:]

        func recordedAttachmentPaths(for entryID: String) -> [String] {
            lock.withLock { _enqueuedAttachmentPathsByEntryID[entryID] ?? [] }
        }

        func setPenHttpUploadHandler(_ handler: (@Sendable (PenHttpUploadRequest) -> PenHttpUploadResponse)?) {
            lock.withLock { _penHttpUploadHandler = handler }
        }

        func setPenHttpFetchHandler(_ handler: (@Sendable (PenHttpRequest) -> PenHttpBinaryResponse)?) {
            lock.withLock { _penHttpFetchHandler = handler }
        }

        func emitInboundFrame(socketID: String, environmentID: String, frameJSON: String) {
            let handler = lock.withLock { _inboundHandler }
            handler?(environmentID, socketID, frameJSON)
        }

        func setActiveMarkdown(_ text: String?, environmentID: String, threadID: String) {
            lock.withLock { _activeMarkdownByKey["\(environmentID)::\(threadID)"] = text }
        }

        func setRPCResponder(_ responder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, json: String?, error: String?))?) {
            lock.withLock { _rpcResponder = responder }
        }

        func recordedRPCParams(for method: String) -> [String] {
            lock.withLock { _rpcParamsByMethod[method] ?? [] }
        }

        func enqueueBatch(_ changes: [NativeClientChange]) {
            let callbacks = lock.withLock { () -> [@Sendable () -> Void] in
                _queuedBatches.append(changes)
                return Array(_wakeCallbacks.values)
            }
            for cb in callbacks { cb() }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 {
            lock.withLock {
                let t = _nextWakeToken
                _nextWakeToken &+= 1
                _wakeCallbacks[t] = onWake
                return t
            }
        }
        func unsubscribeWake(token: UInt64) { lock.withLock { _ = _wakeCallbacks.removeValue(forKey: token) } }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch {
            let next: [NativeClientChange]? = lock.withLock {
                guard !_queuedBatches.isEmpty else { return nil }
                return _queuedBatches.removeFirst()
            }
            if let next {
                return NativeChangeBatch(changes: next, hasMore: lock.withLock { !_queuedBatches.isEmpty })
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
            let responder = lock.withLock { () -> (@Sendable (String, String) -> (ok: Bool, json: String?, error: String?))? in
                _rpcParamsByMethod[method, default: []].append(paramsJSON)
                return _rpcResponder
            }
            if let responder {
                let reply = responder(method, paramsJSON)
                enqueueBatch([.rpcResponseReceived(
                    environmentID: environmentID,
                    requestID: reqID,
                    ok: reply.ok,
                    resultJSON: reply.json,
                    errorCode: reply.ok ? nil : "rpc_error",
                    errorMessage: reply.error
                )])
            }
            return reqID
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            lock.withLock { _activeMarkdownByKey["\(environmentID)::\(threadID)"] }
                ?? inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            lock.withLock { _enqueuedAttachmentPathsByEntryID[entryID] = attachmentPaths }
            return try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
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
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            lock.withLock { _inboundHandler = handler }
            inner.setInboundFrameHandler(handler)
        }

        func penHttpUpload(
            request: PenHttpUploadRequest,
            progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
        ) async throws -> PenHttpUploadResponse {
            progress(1, 1)
            if let handler = lock.withLock({ _penHttpUploadHandler }) {
                return handler(request)
            }
            return PenHttpUploadResponse(status: 200, contentType: "application/json", body: "{}")
        }

        func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
            if let handler = lock.withLock({ _penHttpFetchHandler }) {
                return handler(request)
            }
            return PenHttpBinaryResponse(status: 404, contentType: "", data: Data())
        }
    }

    private func makeConnectedLiveClient(bridge: Wave2ATestBridge, envID: String = "env-hub") -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.wave2a")
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "node-\(envID)",
            displayName: "Hub \(envID)",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: ["https://relay.goat.invalid"],
            direct: [],
            hostAddress: "",
            routeKindRaw: "pen_relay"
        )
        store.savePairedMachines([record])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.machineOrder = [envID]
            client.activeMachineID = envID
            client.pairedMachines[envID] = record
            client.socketIDByEnv[envID] = "sock-\(envID)"
            client.connectionStatusByEnv[envID] = .online
        }
        return client
    }

    private final class AtomicCounter: @unchecked Sendable {
        private let lock = NSLock()
        private var _value = 0
        var value: Int { lock.withLock { _value } }
        func increment() { lock.withLock { _value += 1 } }
    }

    private final class NotificationBox: @unchecked Sendable {
        private let lock = NSLock()
        private var _count = 0
        var count: Int { lock.withLock { _count } }
        func record() { lock.withLock { _count += 1 } }
    }

    // MARK: - iOS-Perf-D #1: updateFeedEnd `|| pinned` bug

    @MainActor
    func testUpdateFeedEndDoesNotMutateObservableWhenAlreadyPinned() async {
        let vm = ThreadDetailViewModel(threadID: "thr-1", machineID: "env-1", client: PreviewGoatCoreClient())
        await vm.load()
        vm.updateFeedEnd(contentFits: false, nearEnd: true, following: true)
        XCTAssertTrue(vm.scrollState.isPinnedToBottom)

        let mutations = AtomicCounter()
        for _ in 0..<200 {
            withObservationTracking {
                _ = vm.scrollState.isPinnedToBottom
                _ = vm.scrollState.unreadWhileDetachedCount
            } onChange: {
                mutations.increment()
            }
            vm.updateFeedEnd(contentFits: false, nearEnd: true, following: true)
        }
        XCTAssertEqual(mutations.value, 0, "Repeated pinned updateFeedEnd calls must not mutate @Observable scrollState")
    }

    // MARK: - iOS-Perf-D #3: Work-log savedOffset @Observable mutations

    @MainActor
    func testWorkLogGroupScrollOffsetMutationDoesNotInvalidateObservableThreadFeedState() {
        let feedState = ThreadFeedState()
        let invalidations = AtomicCounter()
        for i in 0..<120 {
            withObservationTracking {
                _ = feedState.groupScrollOffsets["group-1"]
                _ = feedState.disclosure
            } onChange: {
                invalidations.increment()
            }
            feedState.groupScrollOffsets["group-1"] = CGFloat(i) * 4.5
        }
        XCTAssertEqual(invalidations.value, 0, "120Hz work-log groupScrollOffsets writes must not trigger @Observable invalidations")
        XCTAssertEqual(feedState.groupScrollOffsets["group-1"], 119 * 4.5)
    }

    // MARK: - iOS-Perf-D #4: Hoist NSRegularExpressions to static let

    func testStaticRegexHoistingAcrossThreadAndRichRendererSources() throws {
        let files = [
            "Sources/Features/Threads/Detail/ThreadFeedLink.swift",
            "Sources/Features/Threads/Detail/ThreadArtifactTemplate.swift",
            "Sources/Features/RichContent/Renderers/MermaidDiagramView.swift",
            "Sources/Features/RichContent/Renderers/RichBlockDetector.swift",
        ]
        for file in files {
            let text = try sourceText(file)
            for (index, line) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix("//") { continue }
                if trimmed.contains("NSRegularExpression(") {
                    XCTAssertTrue(
                        trimmed.contains("static let")
                            || trimmed.hasPrefix("(")
                            || trimmed.hasPrefix("return try? NSRegularExpression(")
                            || trimmed.hasPrefix("guard let regex = try? NSRegularExpression("),
                        "\(file):\(index + 1) constructs NSRegularExpression outside static let: \(trimmed)"
                    )
                }
                XCTAssertFalse(
                    trimmed.contains("options: .regularExpression"),
                    "\(file):\(index + 1) compiles inline .regularExpression instead of static let NSRegularExpression: \(trimmed)"
                )
            }
        }
    }

    // MARK: - iOS-Perf-D #5 & #6: ThreadScreenFocusEffects main queue + ThreadAgentsRouteScreen LazyVStack

    func testThreadAgentsRouteScreenUsesLazyVStack() throws {
        let text = try sourceText("Sources/Features/Threads/Agents/ThreadAgentsRouteScreen.swift")
        XCTAssertTrue(text.contains("LazyVStack(spacing: 0)"), "ThreadAgentsRouteScreen roster must use LazyVStack")
    }

    func testThreadScreenFocusEffectsReceivesLiveNotificationsOnMainQueue() throws {
        let text = try sourceText("Sources/Navigation/ThreadScreenFocusEffects.swift")
        XCTAssertTrue(
            text.contains(".goatLiveThreadDidChange)\n                    .receive(on: DispatchQueue.main)")
                || text.contains(".goatLiveThreadDidChange).receive(on: DispatchQueue.main)"),
            "ThreadScreenFocusEffects must deliver .goatLiveThreadDidChange on DispatchQueue.main"
        )
    }

    // MARK: - iOS-Perf-D #5 (dedup) & TF5-A #2 (remote streaming delta handling)

    @MainActor
    func testRemoteThreadMatchesHubLiveDeltaNotificationAndAppliesTail() async {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-hub")
        bridge.setRPCResponder { method, _ in
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr_remote_42","lines":[{"seq":1,"type":"run.started","runId":"r1","at":"2026-12-20T10:00:00Z"}],"hasMore":false}"#, nil)
            }
            return (true, "{}", nil)
        }
        let vm = ThreadDetailViewModel(
            threadID: "env-hub::goat2-remote:node-peer:thr_remote_42",
            machineID: "env-hub",
            client: client
        )
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)
        XCTAssertTrue(vm.matchesLiveThreadNotification([
            "threadId": "env-hub::thr_remote_42",
            "rawThreadId": "thr_remote_42",
            "environmentId": "env-hub",
        ]))
        XCTAssertFalse(vm.matchesLiveThreadNotification([
            "threadId": "env-hub::goat2-remote:node-other:thr_remote_42",
            "rawThreadId": "goat2-remote:node-other:thr_remote_42",
            "environmentId": "env-hub",
        ]))

        vm.handleLiveThreadNotification([
            "threadId": "env-hub::thr_remote_42",
            "rawThreadId": "thr_remote_42",
            "environmentId": "env-hub",
            "deltaItemId": "item-1",
            "deltaOffsetUtf16": UInt64(0),
            "deltaText": "Hello remote",
            "deltaIsFinal": false,
            "deltaRevision": UInt64(0),
        ])
        // Duplicate delivery with revision 0 (e.g. Root + FocusEffects) must not duplicate or double-append.
        vm.handleLiveThreadNotification([
            "threadId": "env-hub::thr_remote_42",
            "rawThreadId": "thr_remote_42",
            "environmentId": "env-hub",
            "deltaItemId": "item-1",
            "deltaOffsetUtf16": UInt64(0),
            "deltaText": "Hello remote",
            "deltaIsFinal": false,
            "deltaRevision": UInt64(0),
        ])
        XCTAssertEqual(vm.streamingTailText, "Hello remote")
    }

    func testRemoteThreadActiveMarkdownSnapshotUsesWireThreadID() async throws {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-hub")
        bridge.setActiveMarkdown("Live streamed remote reply", environmentID: "env-hub", threadID: "thr_r1")
        bridge.setRPCResponder { method, _ in
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr_r1","lines":[{"seq":1,"type":"run.started","runId":"r1","at":"2026-12-20T10:00:00Z"}],"hasMore":false}"#, nil)
            }
            return (true, "{}", nil)
        }
        let detail = try await client.loadThreadDetail(
            threadID: "env-hub::goat2-remote:node-peer:thr_r1",
            machineID: "env-hub"
        )
        XCTAssertEqual(detail.messages.last?.body, "Live streamed remote reply")
        XCTAssertEqual(detail.messages.last?.isStreaming, true)
    }

    func testRemoteThreadStopAndResumeIncludeRemoteMachineWire() async throws {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-hub")
        bridge.setRPCResponder { method, _ in
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr_r2","lines":[],"hasMore":false}"#, nil)
            }
            return (true, "{}", nil)
        }
        _ = try await client.stopThreadRun(threadID: "env-hub::goat2-remote:node-peer:thr_r2")
        _ = try await client.resumeThread(threadID: "env-hub::goat2-remote:node-peer:thr_r2")

        let stopParams = try XCTUnwrap(bridge.recordedRPCParams(for: "stop_thread").first)
        let stopObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(stopParams))
        XCTAssertEqual(stopObj["threadId"] as? String, "thr_r2")
        XCTAssertEqual((stopObj["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")

        let resumeParams = try XCTUnwrap(bridge.recordedRPCParams(for: "resume_queue").first)
        let resumeObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resumeParams))
        XCTAssertEqual(resumeObj["threadId"] as? String, "thr_r2")
        XCTAssertEqual((resumeObj["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")
    }

    // MARK: - TF5-A #1: Pending outbox drain notification for thread messages

    func testQueueAndCancelThreadOutboxPostsScopedPendingOutboxNotification() async throws {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-1")
        bridge.setRPCResponder { _, _ in (true, "{}", nil) }

        let received = NotificationBox()
        let token = NotificationCenter.default.addObserver(
            forName: .goatPendingOutboxDidChange,
            object: nil,
            queue: nil
        ) { _ in
            received.record()
        }
        defer { NotificationCenter.default.removeObserver(token) }

        // Offline, because a message queued while connected is sent at once and could be gone before the cancel.
        _ = client.lock.withLock { client.socketIDByEnv.removeValue(forKey: "env-1") }
        let entry = try await client.queueOutboxMessage(threadID: "env-1::thr-42", text: "queued hello", attachments: [])
        try await client.cancelOutboxMessage(entryID: entry.id)

        XCTAssertGreaterThanOrEqual(received.count, 2, "Queueing and cancelling thread outbox entries must notify .goatPendingOutboxDidChange")
    }

    // MARK: - iOS-Perf-D #2: Single JSON parse, zero re-encode, zero ISO8601DateFormatter allocations

    func testThreadRFC3339ParserParsesStandardAndFractionalWithoutFallbackAllocations() throws {
        ThreadRFC3339Parser.resetPerfCountersForTesting()
        let samples = [
            ("2026-12-20T10:15:30Z", 1_797_761_730_000 as Int64),
            ("2026-12-20T10:15:30.250Z", 1_797_761_730_250 as Int64),
            ("2026-12-20T19:15:30.5+09:00", 1_797_761_730_500 as Int64),
            ("2024-02-29T00:00:00Z", 1_709_164_800_000 as Int64),
            ("2026-12-20T05:15:30-05:00", 1_797_761_730_000 as Int64),
        ]
        for (raw, expectedMs) in samples {
            XCTAssertEqual(ThreadRFC3339Parser.parseMs(raw), expectedMs, raw)
        }
        for i in 0..<800 {
            let sec = String(format: "%02d", i % 60)
            let ms = String(format: "%03d", i % 1000)
            XCTAssertNotNil(ThreadRFC3339Parser.parseDate("2026-12-20T10:00:\(sec).\(ms)Z"))
        }
        XCTAssertEqual(ThreadRFC3339Parser.perfFallbackFormatterCalls, 0, "Standard RFC3339 timestamps must not allocate or invoke fallback ISO8601DateFormatter")
        XCTAssertNil(ThreadRFC3339Parser.parseMs("not-a-timestamp"))
    }

    func testLoadThreadDetailAndPaginationPerformSingleJSONParseAndZeroReEncodes() async throws {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-1")

        let latestLines = (51...100).map { seq -> String in
            #"{"seq":\#(seq),"type":"item.completed","runId":"run-1","at":"2026-12-20T10:00:\#(String(format: "%02d", seq % 60)).123Z","item":{"id":"m-\#(seq)","type":"assistant_message","text":"Turn \#(seq)"}}"#
        }.joined(separator: ",")
        let olderLines = (1...50).map { seq -> String in
            #"{"seq":\#(seq),"type":"item.completed","runId":"run-0","at":"2026-12-20T09:59:\#(String(format: "%02d", seq % 60)).456Z","item":{"id":"m-\#(seq)","type":"assistant_message","text":"Turn \#(seq)"}}"#
        }.joined(separator: ",")

        bridge.setRPCResponder { method, paramsJSON in
            guard method == "read_page" else { return (true, "{}", nil) }
            let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let before = LiveGoatCoreClientProjections.uint64Value(obj?["before"]) ?? 0
            if before <= 51 {
                return (true, #"{"type":"page","threadId":"thr-perf","lines":[\#(olderLines)],"hasMore":false}"#, nil)
            }
            return (true, #"{"type":"page","threadId":"thr-perf","lines":[\#(latestLines)],"hasMore":true,"slashCommands":[{"name":"compact","description":"Compact history"}]}"#, nil)
        }

        ThreadHistoryPagePerfCounters.resetForTesting()
        ThreadRFC3339Parser.resetPerfCountersForTesting()

        let detail = try await client.loadThreadDetail(threadID: "env-1::thr-perf", machineID: "env-1")
        XCTAssertEqual(detail.messages.count, 50)
        XCTAssertEqual(detail.hasMoreHistory, true)
        XCTAssertEqual(detail.oldestHistorySeq, 51)
        XCTAssertEqual(detail.sideChatAllowed, true)
        XCTAssertEqual(detail.providerSlashCommands.map(\.name), ["compact"])
        XCTAssertNotNil(detail.messages.first?.createdAt)
        XCTAssertEqual(ThreadHistoryPagePerfCounters.jsonParseCount, 1, "loadThreadDetail must parse read_page JSON exactly once")
        XCTAssertEqual(ThreadHistoryPagePerfCounters.jsonEncodeCount, 0, "loadThreadDetail must perform zero JSON re-encodes")
        XCTAssertEqual(ThreadRFC3339Parser.perfFallbackFormatterCalls, 0)

        let older = try await client.loadOlderThreadHistory(threadID: "env-1::thr-perf", machineID: "env-1", beforeSeq: 51, limit: 50)
        XCTAssertEqual(older.detail.messages.count, 100)
        XCTAssertEqual(older.loadedLineCount, 50)
        XCTAssertEqual(ThreadHistoryPagePerfCounters.jsonParseCount, 2, "loadOlderThreadHistory must add exactly one JSON parse")
        XCTAssertEqual(ThreadHistoryPagePerfCounters.jsonEncodeCount, 0, "loadOlderThreadHistory must perform zero JSON re-encodes")
        XCTAssertEqual(ThreadRFC3339Parser.perfFallbackFormatterCalls, 0)
    }

    // MARK: - iOS-Perf-D #3 & #7: Work-log fade buckets & ThreadShimmerLabel background pause

    func testWorkLogEdgeFadeStateIsConstantDuringMidScroll() {
        let midA = ThreadWorkGroupDetailList<EmptyView>.EdgeFadeState.from(offset: 40, contentHeight: 600, viewportHeight: 256)
        let midB = ThreadWorkGroupDetailList<EmptyView>.EdgeFadeState.from(offset: 180, contentHeight: 600, viewportHeight: 256)
        XCTAssertEqual(midA, midB)
        XCTAssertEqual(midA.topBucket, 2)
        XCTAssertEqual(midA.bottomBucket, 2)

        let top = ThreadWorkGroupDetailList<EmptyView>.EdgeFadeState.from(offset: 0, contentHeight: 600, viewportHeight: 256)
        XCTAssertEqual(top.topBucket, 0)
        XCTAssertEqual(top.bottomBucket, 2)
    }

    func testThreadShimmerLabelPausesWhenBackgroundedOrReducedMotion() {
        XCTAssertTrue(ThreadShimmerLabel.shouldAnimate(reduceMotion: false, scenePhase: .active))
        XCTAssertFalse(ThreadShimmerLabel.shouldAnimate(reduceMotion: false, scenePhase: .background))
        XCTAssertFalse(ThreadShimmerLabel.shouldAnimate(reduceMotion: false, scenePhase: .inactive))
        XCTAssertFalse(ThreadShimmerLabel.shouldAnimate(reduceMotion: true, scenePhase: .active))
    }

    // MARK: - TF5-A #1: PendingOutboxChangeClassifier & ViewModel outbox notification scoping

    func testPendingOutboxChangeClassifierCoversBothNewThreadsAndThreadMessages() {
        let classification = PendingOutboxChangeClassifier.classify([
            PendingOutboxDrainEvent(entryID: "outbox-req-1", environmentID: "env-1", scopeID: "thr-42"),
            PendingOutboxDrainEvent(entryID: "new-thread-m9", environmentID: "env-2", scopeID: "thr-new"),
        ])
        XCTAssertTrue(classification.shouldNotify)
        XCTAssertTrue(classification.hasNewThreadChanges)
        XCTAssertTrue(classification.affectedRawThreadIDs.contains("thr-42"))
        XCTAssertTrue(classification.affectedThreadIDs.contains("env-1::thr-42"))
        XCTAssertTrue(classification.affectedEnvironmentIDs.contains("env-1"))
    }

    func testThreadNotificationStructuralFilterSkipsNonFinalDeltasAndForeignThreads() {
        XCTAssertFalse(LiveGoatCoreClient.threadNotificationAffectsStructuralState(
            ["environmentId": "env-1", "rawThreadId": "thr-1", "deltaText": "tok", "deltaIsFinal": false],
            environmentID: "env-1",
            rawThreadID: "thr-1"
        ))
        XCTAssertTrue(LiveGoatCoreClient.threadNotificationAffectsStructuralState(
            ["environmentId": "env-1", "rawThreadId": "thr-1", "deltaText": "done", "deltaIsFinal": true],
            environmentID: "env-1",
            rawThreadID: "thr-1"
        ))
        XCTAssertFalse(LiveGoatCoreClient.threadNotificationAffectsStructuralState(
            ["environmentId": "env-1", "rawThreadId": "thr-other"],
            environmentID: "env-1",
            rawThreadID: "thr-1"
        ))
        XCTAssertTrue(LiveGoatCoreClient.threadNotificationAffectsStructuralState(
            ["environmentId": "env-hub", "rawThreadId": "thr-peer"],
            environmentID: "env-hub",
            rawThreadID: "goat2-remote:node-a:thr-peer"
        ))
    }

    // MARK: - TF5-A #3 & #4: Fork, Clear Session, and Queued Message Edit Contracts & ViewModel

    func testForkThreadClearSessionAndEditQueuedRPCContracts() async throws {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-hub")
        bridge.setRPCResponder { method, _ in
            switch method {
            case "fork_thread":
                return (true, #"{"forkedThread":{"threadId":"thr-forked-1","title":"Forked copy"}}"#, nil)
            case "clear_session":
                return (true, #"{"cleared":true}"#, nil)
            case "read_page":
                return (true, #"{"type":"page","threadId":"thr-local","lines":[],"hasMore":false}"#, nil)
            case "edit_queued":
                return (true, #"{"queueState":{"items":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        // 1. Remote fork_thread includes runId, title, and machine, and preserves `goat2-remote:<node>:` routing
        let forked = try await client.forkThread(
            threadID: "env-hub::goat2-remote:node-peer:thr-src",
            runID: "run-9",
            title: "Branch A"
        )
        XCTAssertEqual(forked.id, "env-hub::goat2-remote:node-peer:thr-forked-1")
        let forkParams = try XCTUnwrap(bridge.recordedRPCParams(for: "fork_thread").first)
        let forkObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(forkParams))
        XCTAssertEqual(forkObj["threadId"] as? String, "thr-src")
        XCTAssertEqual(forkObj["runId"] as? String, "run-9")
        XCTAssertEqual(forkObj["title"] as? String, "Branch A")
        XCTAssertEqual((forkObj["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")

        // 2. Local clear_session succeeds with reason = user_clear; remote refuses
        let cleared = try await client.clearThreadSession(threadID: "env-hub::thr-local")
        XCTAssertTrue(cleared.messages.isEmpty)
        let clearParams = try XCTUnwrap(bridge.recordedRPCParams(for: "clear_session").first)
        let clearObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(clearParams))
        XCTAssertEqual(clearObj["threadId"] as? String, "thr-local")
        XCTAssertEqual(clearObj["reason"] as? String, "user_clear")

        do {
            _ = try await client.clearThreadSession(threadID: "env-hub::goat2-remote:node-peer:thr-src")
            XCTFail("Remote clearThreadSession must refuse")
        } catch {
            // Expected refusal per host phone_policy.rs (ClearSession { machine: None })
        }

        // 3a. Local SQLite outbox entry (`outbox-*`) edits cleanly in SQLite while online WITHOUT failing on host `edit_queued`,
        //     and preserves staged attachment paths!
        let attachment = ComposerAttachmentItem(
            id: "att-q-1",
            fileName: "shot.png",
            mimeType: "image/png",
            sizeLabel: "1 KB",
            localURI: "file:///tmp/shot.png"
        )
        let queued = try await client.queueOutboxMessage(threadID: "env-hub::thr-local", text: "original", attachments: [attachment])
        let editedLocal = try await client.editQueuedMessage(threadID: "env-hub::thr-local", entryID: queued.id, newText: "revised local prompt")
        XCTAssertEqual(editedLocal.text, "revised local prompt")
        XCTAssertTrue(bridge.recordedRPCParams(for: "edit_queued").isEmpty, "Local outbox-* edits must not call host edit_queued")
        let persistedAfterEdit = try XCTUnwrap(bridge.listOutbox(environmentID: "env-hub", scopeID: "thr-local").first(where: { $0.entryID == queued.id }))
        XCTAssertEqual(bridge.recordedAttachmentPaths(for: queued.id), ["file:///tmp/shot.png"], "Editing a local queued message must preserve its staged attachment paths")
        let persistedPayload = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(persistedAfterEdit.payloadJSON))
        XCTAssertEqual(persistedPayload["text"] as? String, "revised local prompt")

        // 3b. Host-queued entry (`inp_host_1`, not in local outbox) calls canonical `edit_queued` RPC!
        let editedHost = try await client.editQueuedMessage(threadID: "env-hub::thr-local", entryID: "inp_host_1", newText: "revised host prompt")
        XCTAssertEqual(editedHost.text, "revised host prompt")
        let editParams = try XCTUnwrap(bridge.recordedRPCParams(for: "edit_queued").first)
        let editObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(editParams))
        XCTAssertEqual(editObj["inputId"] as? String, "inp_host_1")
        XCTAssertEqual(editObj["text"] as? String, "revised host prompt")

        // 3c. Post-restart offline edit of a persisted SQLite entry (not in `outboxScopeByEntryID`) updates SQLite cleanly!
        let postRestartID = "outbox-persisted-restart-1"
        _ = try bridge.enqueueOutbox(
            entryID: postRestartID,
            clientRequestID: "req-restart-1",
            environmentID: "env-hub",
            scopeID: "thr-local",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-local","text":"before restart","mode":"followup"}"#,
            attachmentPaths: []
        )
        _ = client.lock.withLock { client.socketIDByEnv.removeValue(forKey: "env-hub") }
        let editedOffline = try await client.editQueuedMessage(threadID: "env-hub::thr-local", entryID: postRestartID, newText: "after restart edit")
        XCTAssertEqual(editedOffline.text, "after restart edit")
        let persistedOffline = try XCTUnwrap(bridge.listOutbox(environmentID: "env-hub", scopeID: "thr-local").first(where: { $0.entryID == postRestartID }))
        let offlinePayload = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(persistedOffline.payloadJSON))
        XCTAssertEqual(offlinePayload["text"] as? String, "after restart edit")
    }

    @MainActor
    func testViewModelQueuedEditLifecycleAndSessionActions() async throws {
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-1")
        bridge.setRPCResponder { method, _ in
            switch method {
            case "read_page":
                return (true, #"{"type":"page","threadId":"thr-1","lines":[{"seq":1,"type":"item.completed","runId":"r1","at":"2026-12-20T10:00:00Z","item":{"id":"a1","type":"assistant_message","text":"Done"}}],"hasMore":false}"#, nil)
            case "fork_thread":
                return (true, #"{"forkedThread":{"threadId":"thr-fork-99","title":"Forked"}}"#, nil)
            case "clear_session":
                return (true, #"{"cleared":true}"#, nil)
            case "edit_queued":
                return (true, #"{"queueState":{"items":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: client)
        await vm.load()
        XCTAssertTrue(vm.canForkThread)
        XCTAssertTrue(vm.canClearSession)

        // Queue a message and begin editing it. Offline, because a message queued while connected is sent at once.
        let socketID = client.lock.withLock { client.socketIDByEnv.removeValue(forKey: "env-1") }
        vm.draftText = "initial queued"
        await vm.queueCurrentDraftToOutbox()
        let entry = try XCTUnwrap(vm.outboxEntries.first)
        vm.beginEditingQueuedMessage(entry)
        XCTAssertEqual(vm.editingQueuedEntry?.id, entry.id)
        XCTAssertEqual(vm.draftText, "initial queued")
        XCTAssertTrue(vm.trailingControlInput.isEditingQueuedMessage)

        vm.draftText = "updated queued"
        let saved = await vm.sendDraft()
        XCTAssertTrue(saved)
        XCTAssertNil(vm.editingQueuedEntry)
        XCTAssertEqual(vm.draftText, "")
        XCTAssertEqual(vm.outboxEntries.first?.text, "updated queued")
        client.lock.withLock { client.socketIDByEnv["env-1"] = socketID }

        // Fork and clear session
        let forked = await vm.forkThread(runID: "r1")
        XCTAssertEqual(forked?.id, "env-1::thr-fork-99")
        XCTAssertEqual(vm.openedForkedThread?.id, "env-1::thr-fork-99")
        vm.consumeOpenedForkedThread()
        XCTAssertNil(vm.openedForkedThread)

        let cleared = await vm.clearSession()
        XCTAssertTrue(cleared)

        // Cancelling a queued entry while editing clears `editingQueuedEntry` and restores stashed draft;
        // draining via `applyLoadedDetail` also clears `editingQueuedEntry` without zombie re-insertion.
        // Offline again, so the message is still waiting when it is cancelled.
        let secondSocketID = client.lock.withLock { client.socketIDByEnv.removeValue(forKey: "env-1") }
        vm.draftText = "unsent draft"
        await vm.queueCurrentDraftToOutbox()
        let q2 = try XCTUnwrap(vm.outboxEntries.last)
        vm.draftText = "keep my wip"
        vm.beginEditingQueuedMessage(q2)
        XCTAssertEqual(vm.editingQueuedEntry?.id, q2.id)
        XCTAssertEqual(vm.draftText, "unsent draft")
        await vm.cancelOutboxEntry(id: q2.id)
        XCTAssertNil(vm.editingQueuedEntry)
        XCTAssertEqual(vm.draftText, "keep my wip")
        client.lock.withLock { client.socketIDByEnv["env-1"] = secondSocketID }

        // Scoped remote thread (`env-1::goat2-remote:peer-2:thr-r`) must have `canClearSession == false`
        let remoteVM = ThreadDetailViewModel(
            threadID: "env-1::goat2-remote:peer-2:thr-r",
            machineID: "env-1",
            client: client
        )
        await remoteVM.load()
        XCTAssertTrue(remoteVM.canForkThread)
        XCTAssertFalse(remoteVM.canClearSession, "Scoped remote thread must disable /clear")
    }

    // MARK: - TF5-A #5: Mentions (`@thread:`) & Hoisted Regex Behavioral Parity

    func testComposerMentionThreadCandidatesAndSearchQuery() throws {
        let t1 = ThreadSummary(
            id: "env-1::thr-abc",
            title: "Fix [Auth] Flow",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "env-1"
        )
        let selfThread = ThreadSummary(
            id: "env-1::thr-current",
            title: "Current",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "env-1"
        )
        let candidates = ComposerMentionSource.threadCandidates([t1, selfThread], excludingThreadID: "env-1::thr-current")
        XCTAssertEqual(candidates.count, 1)
        XCTAssertEqual(candidates[0].kind, .thread)
        XCTAssertEqual(candidates[0].action, .insert("[Fix (Auth) Flow](goat-thread://v1/thr-abc)"))

        let threadTrigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@thread:auth", cursorUTF16: 12))
        XCTAssertEqual(ComposerMentionSource.threadSearchQuery(for: threadTrigger), "auth")
        XCTAssertNil(ComposerMentionSource.fileSearchQuery(for: threadTrigger))

        let bareTrigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@", cursorUTF16: 1))
        XCTAssertNil(ComposerMentionSource.threadSearchQuery(for: bareTrigger))
    }

    func testHoistedRegexParsersPreserveBehavioralParity() {
        XCTAssertEqual(ThreadFeedLink.classify("Sources/App.swift:42"), .file(path: "Sources/App.swift", line: 42))
        XCTAssertEqual(ThreadFeedLink.classify("Sources/App.swift#L19"), .file(path: "Sources/App.swift", line: 19))
        XCTAssertEqual(ThreadFeedLink.classify("https://goat.si/docs"), .web(URL(string: "https://goat.si/docs")!))

        let template = ThreadArtifactTemplate.directive(
            #"::artifact-template{artifact_kind="document" display_name="Spec" skill_directory="/Users/jun/skills" skill_name="artifact-template-spec"}"#
        )
        XCTAssertEqual(template?.displayName, "Spec")
        XCTAssertEqual(template?.kind, .document)

        let meta = RichBlockDetector.parseFenceMetadata(#"mode=wide title="Perf Chart""#)
        XCTAssertEqual(meta.displayMode, .wide)
        XCTAssertEqual(meta.title, "Perf Chart")
    }

    // MARK: - Build 5 Real-iPhone QA: Sent Photo `Image unavailable | Retry` Regression Tests

    private static func makeMinimalPNG() -> Data {
        let base64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
        return Data(base64Encoded: base64) ?? Data([0x89, 0x50, 0x4E, 0x47])
    }

    @MainActor
    func testSentAttachmentThreadRefNormalizesRemotePrefixedAndScopedThreads() async throws {
        // 1. Remote-prefixed thread (`envHub::goat2-remote:peer-studio:thr-9`) must resolve to peer nodeId + inner threadId
        let remoteRef = ThreadDetailView.resolvedSentAttachmentThreadRef(
            threadID: "env-hub::goat2-remote:peer-studio:thr-9",
            machineID: "env-hub",
            loadedMachineID: "env-hub"
        )
        XCTAssertEqual(remoteRef, GoatThreadRef(environmentId: "peer-studio", threadId: "thr-9"))

        let bareRemoteRef = ThreadDetailView.resolvedSentAttachmentThreadRef(
            threadID: "goat2-remote:peer-studio:thr-9",
            machineID: "env-hub",
            loadedMachineID: ""
        )
        XCTAssertEqual(bareRemoteRef, GoatThreadRef(environmentId: "peer-studio", threadId: "thr-9"))

        // 2. Scoped thread whose `machineID` differs from scope must match scope env (never throw "different computer")
        let scopedRef = ThreadDetailView.resolvedSentAttachmentThreadRef(
            threadID: "env-hub::thr-9",
            machineID: "peer-studio",
            loadedMachineID: "peer-studio"
        )
        XCTAssertEqual(scopedRef, GoatThreadRef(environmentId: "env-hub", threadId: "env-hub::thr-9"))

        // 3. Scoped thread before initial load (`machineID == nil`, `loadedMachineID == ""`) still yields valid env
        let preLoadRef = ThreadDetailView.resolvedSentAttachmentThreadRef(
            threadID: "env-a::thr-1",
            machineID: nil,
            loadedMachineID: ""
        )
        XCTAssertEqual(preLoadRef, GoatThreadRef(environmentId: "env-a", threadId: "env-a::thr-1"))

        // 4. End-to-end: loading a sent attachment through `LiveGoatCoreClient` for a fleet-relayed remote thread
        //    routes `create_asset_url` with inner `threadId` + `machine: { nodeId }` and returns PNG bytes!
        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-hub")
        let pngData = Self.makeMinimalPNG()
        bridge.emitInboundFrame(
            socketID: "sock-env-hub",
            environmentID: "env-hub",
            frameJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
        )
        bridge.emitInboundFrame(
            socketID: "sock-env-hub",
            environmentID: "env-hub",
            frameJSON: #"{"type":"card_changed","card":{"id":"thr-9","title":"Remote","machine":{"nodeId":"peer-studio","name":"Mac Studio"}}}"#
        )
        bridge.setRPCResponder { method, _ in
            if method == "create_asset_url" {
                return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok64hex0123456789/att_rem_1.png","expiresAt":9999999999999}}"#, nil)
            }
            return (true, "{}", nil)
        }
        bridge.setPenHttpFetchHandler { req in
            XCTAssertEqual(req.path, "/api/assets/tok64hex0123456789/att_rem_1.png")
            return PenHttpBinaryResponse(status: 200, contentType: "image/png", data: pngData)
        }

        let loader = try XCTUnwrap(SentAttachmentAccess.loader(client, for: remoteRef))
        let att = ThreadMessageAttachment(id: "att_rem_1", kind: .image, name: "shot1.png", mimeType: "image/png", sizeBytes: pngData.count)
        let fetched = try await loader.loadSentAttachment(thread: remoteRef, attachment: att)
        XCTAssertEqual(fetched, pngData)

        let assetParams = try XCTUnwrap(bridge.recordedRPCParams(for: "create_asset_url").first)
        let assetObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(assetParams))
        XCTAssertEqual(assetObj["threadId"] as? String, "thr-9")
        XCTAssertEqual(assetObj["attachmentId"] as? String, "att_rem_1")
        XCTAssertEqual((assetObj["machine"] as? [String: Any])?["nodeId"] as? String, "peer-studio")
    }

    @MainActor
    func testApplyLoadedDetailPreserves4SentPNGPreviewsAcrossRemoteAttachmentIDRewriteAndFeed() async throws {
        let png1 = Self.makeMinimalPNG()
        var png2 = png1; png2.append(contentsOf: [0x00, 0x01])
        var png3 = png1; png3.append(contentsOf: [0x00, 0x02, 0x03])
        var png4 = png1; png4.append(contentsOf: [0x00, 0x04, 0x05, 0x06])
        let pngs = [png1, png2, png3, png4]

        let bridge = Wave2ATestBridge()
        let client = makeConnectedLiveClient(bridge: bridge, envID: "env-hub")
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("wave2a-4shots-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        var staged: [ComposerAttachmentItem] = []
        for (idx, bytes) in pngs.enumerated() {
            let fileURL = tempDir.appendingPathComponent("Screenshot_\(idx + 1).png")
            try bytes.write(to: fileURL)
            staged.append(ComposerAttachmentItem(
                id: "staged-\(idx + 1)",
                fileName: "Screenshot_\(idx + 1).png",
                mimeType: "image/png",
                sizeLabel: "\(bytes.count) B",
                localURI: fileURL.absoluteString
            ))
        }

        let uploadCounter = AtomicCounter()
        // Server page returns NEW remote-forwarded attachment IDs (`att_remote_1..4`) with zero inline bytes,
        // matching `crates/goat2-host-core/src/mcp/remote_dispatch/ui_control.rs:319` (`remote_attachments::forward`).
        let refreshedPageJSON = """
        {
          "type": "page",
          "threadId": "thr-rem",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 10, "at": "2026-12-20T11:30:00Z",
              "type": "input.accepted",
              "inputId": "inp_4shots",
              "from": { "kind": "user" },
              "text": "4 screenshots",
              "attachments": [
                { "type": "image", "id": "att_remote_1", "name": "Screenshot_1.png", "mimeType": "image/png", "sizeBytes": \(png1.count) },
                { "type": "image", "id": "att_remote_2", "name": "Screenshot_2.png", "mimeType": "image/png", "sizeBytes": \(png2.count) },
                { "type": "image", "id": "att_remote_3", "name": "Screenshot_3.png", "mimeType": "image/png", "sizeBytes": \(png3.count) },
                { "type": "image", "id": "att_remote_4", "name": "Screenshot_4.png", "mimeType": "image/png", "sizeBytes": \(png4.count) }
              ]
            }
          ]
        }
        """
        let pageFlip = AtomicCounter()
        bridge.setRPCResponder { method, _ in
            switch method {
            case "create_attachment_upload_url":
                uploadCounter.increment()
                let n = uploadCounter.value
                return (true, #"{"attachmentUpload":{"attachmentId":"att_hub_\#(n)","relativeUrl":"/api/attachments/upload/tok_\#(n)","expiresAt":9999999999999}}"#, nil)
            case "send_input":
                pageFlip.increment()
                return (true, #"{"inputId":"inp_4shots"}"#, nil)
            case "read_page":
                if pageFlip.value == 0 {
                    return (true, #"{"type":"page","threadId":"thr-rem","hasMore":false,"lines":[]}"#, nil)
                }
                return (true, refreshedPageJSON, nil)
            default:
                return (true, "{}", nil)
            }
        }
        bridge.setPenHttpUploadHandler { _ in
            let idx = max(1, min(4, uploadCounter.value))
            let bytes = pngs[idx - 1]
            return PenHttpUploadResponse(
                status: 200,
                contentType: "application/json",
                body: #"{"type":"image","id":"att_hub_\#(idx)","name":"Screenshot_\#(idx).png","mimeType":"image/png","sizeBytes":\#(bytes.count)}"#
            )
        }

        let vm = ThreadDetailViewModel(
            threadID: "env-hub::goat2-remote:peer-studio:thr-rem",
            machineID: "env-hub",
            client: client
        )
        await vm.load()
        vm.draftText = "4 screenshots"
        for item in staged { vm.addStagedAttachment(item) }
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)

        // Verify send_input routed to inner remote thread with `machine` and draft uploads omitted `threadId`.
        let sendParams = try XCTUnwrap(bridge.recordedRPCParams(for: "send_input").first)
        let sendObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sendParams))
        XCTAssertEqual(sendObj["threadId"] as? String, "thr-rem")
        XCTAssertEqual((sendObj["machine"] as? [String: Any])?["nodeId"] as? String, "peer-studio")
        let uploadSpecs = bridge.recordedRPCParams(for: "create_attachment_upload_url")
        XCTAssertEqual(uploadSpecs.count, 4)
        for spec in uploadSpecs {
            let obj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(spec))
            XCTAssertNil(obj["threadId"], "Remote-forwarded attachments must upload as hub drafts (no threadId)")
        }

        // Trigger TWO consecutive server refreshes returning rewritten remote IDs (`att_remote_1..4`) with zero inline bytes.
        await vm.refreshSilently(afterSave: false)
        await vm.refreshSilently(afterSave: false)

        let msg = try XCTUnwrap(vm.messages.first(where: { $0.id == "inp_4shots" }))
        XCTAssertEqual(msg.attachments.count, 4)
        for (idx, att) in msg.attachments.enumerated() {
            XCTAssertEqual(att.id, "att_remote_\(idx + 1)")
            XCTAssertEqual(
                att.localPreviewData,
                pngs[idx],
                "Tile \(idx + 1) must preserve localPreviewData even after remote attachment ID rewrite and multiple refreshes"
            )
        }
        if let feed = vm.feedDetail?.feed,
           let feedMsg = feed.entries.compactMap({ entry -> ThreadFeedMessage? in
               if case .message(let m) = entry, m.id == "inp_4shots" { return m }
               return nil
           }).first
        {
            XCTAssertEqual(feedMsg.item.attachments.count, 4)
            for (idx, att) in feedMsg.item.attachments.enumerated() {
                XCTAssertEqual(att.localPreviewData, pngs[idx], "Feed entry tile \(idx + 1) must also retain localPreviewData")
            }
        }
    }

    func testThreadPageAndFeedProjectionInheritInputAcceptedAttachmentsWhenUserMessageOmitsThem() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "thr-inherit",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-20T12:00:00Z",
              "type": "input.accepted",
              "inputId": "inp_4shots",
              "from": { "kind": "user" },
              "text": "Look at these 4 screenshots",
              "attachments": [
                { "type": "image", "id": "att_1", "name": "s1.png", "mimeType": "image/png", "sizeBytes": 100 },
                { "type": "image", "id": "att_2", "name": "s2.png", "mimeType": "image/png", "sizeBytes": 200 },
                { "type": "image", "id": "att_3", "name": "s3.png", "mimeType": "image/png", "sizeBytes": 300 },
                { "type": "image", "id": "att_4", "name": "s4.png", "mimeType": "image/png", "sizeBytes": 400 }
              ]
            },
            {
              "v": 1, "seq": 2, "at": "2026-12-20T12:00:01Z",
              "type": "item.completed", "runId": "run-1",
              "item": {
                "id": "item-u1",
                "type": "user_message",
                "messageId": "inp_4shots",
                "text": "Look at these 4 screenshots",
                "attachments": []
              }
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let msg = try XCTUnwrap(projected.messages.first(where: { $0.id == "inp_4shots" }))
        XCTAssertEqual(msg.attachments.map(\.id), ["att_1", "att_2", "att_3", "att_4"])

        let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        ))
        let feedMsg = try XCTUnwrap(feed.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let m) = entry, m.id == "inp_4shots" { return m }
            return nil
        }.first)
        XCTAssertEqual(feedMsg.item.attachments.map(\.id), ["att_1", "att_2", "att_3", "att_4"])
    }
}
