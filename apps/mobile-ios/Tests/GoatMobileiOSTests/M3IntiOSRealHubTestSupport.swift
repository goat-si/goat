import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Deterministic Fake NativeClientBridge & Test Doubles

final class FakeNativeClientBridge: NativeClientBridgeProtocol, @unchecked Sendable {
    struct RecordedRPC: Equatable {
        let environmentID: String
        let socketID: String
        let method: String
        let paramsJSON: String
        let clientRequestID: String?
    }

    private let lock = NSLock()
    var wakeCallback: (@Sendable () -> Void)?
    var pendingBatches: [NativeChangeBatch] = []
    var openedSockets: [PenOpenSocketRequest] = []
    var failingConnectEnvironments: Set<String> = []
    /// Optional per-attempt override for `openManagedSocket` so tests can simulate `4404` closes before success.
    var openSocketHandler: (@Sendable (_ environmentID: String, _ request: PenOpenSocketRequest, _ attempt: Int) -> NativeChangeBatch?)?
    var closedSockets: [String] = []
    var rawFramesSent: [(socketID: String, text: String)] = []
    var subscribedTopics: [(environmentID: String, topic: String, paramsJSON: String?)] = []
    var recordedRPCs: [RecordedRPC] = []
    var pairHttpCalls: [(method: String, path: String, body: String?)] = []
    var closedPairingHandles: [String] = []
    var rpcResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?))?
    var pairHttpResponder: (@Sendable (_ method: String, _ path: String, _ body: String?) -> PenPairingHttpResponse)?
    var pairHttpByHandleResponder: (@Sendable (_ handleID: String, _ method: String, _ path: String, _ body: String?) throws -> PenPairingHttpResponse)?
    var pairOpenResponder: (@Sendable (_ request: PenPairingDialRequest, _ index: Int) throws -> PenPairingOpenedRecord)?
    var recordedPenHttpUploads: [PenHttpUploadRequest] = []
    var penHttpUploadHandler: (@Sendable (_ request: PenHttpUploadRequest) throws -> PenHttpUploadResponse)?
    var recordedPenHttpRequests: [PenHttpRequest] = []
    var penHttpRequestHandler: (@Sendable (_ request: PenHttpRequest) throws -> PenHttpUploadResponse)?
    var recordedPenHttpBinaryUploads: [(request: PenHttpRequest, body: Data)] = []
    var penHttpBinaryUploadHandler: (@Sendable (_ request: PenHttpRequest, _ body: Data) throws -> PenHttpUploadResponse)?
    var recordedPenHttpFetches: [PenHttpRequest] = []
    var penHttpFetchHandler: (@Sendable (_ request: PenHttpRequest, _ maxBytes: UInt64) throws -> PenHttpBinaryResponse)?
    var shellCards: [NativeShellCardRecord] = []
    var shellSummaryResult: NativeShellSummaryRecord?
    var activityItems: [NativeActivityItemRecord] = []
    var markdownOverride: String?
    var outboxEntries: [NativeOutboxEntryRecord] = []
    var activeSurfaces: [NativeClientSurface] = []
    var pairOpenRequests: [PenPairingDialRequest] = []
    var newIdentityCount = 0
    var inboundFrameHandler: (@Sendable (String, String, String) -> Void)?
    var socketCloseDetailHandler: (@Sendable (String, String, UInt16, String, String?) -> Void)?
    var quiesceReport = NativeQuiesceReport(totalOpenConnectionsAfter: 0, safeToSuspend: true)
    var throwOnQuiesce = false
    var nextReqSeq = 0

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 {
        lock.withLock { wakeCallback = onWake }
        return 1
    }

    func unsubscribeWake(token: UInt64) {
        lock.withLock { wakeCallback = nil }
    }

    func triggerWake(with batch: NativeChangeBatch) {
        let cb = lock.withLock { () -> (@Sendable () -> Void)? in
            pendingBatches.append(batch)
            return wakeCallback
        }
        cb?()
    }

    func drainChanges(maxItems: UInt32) -> NativeChangeBatch {
        lock.withLock {
            guard !pendingBatches.isEmpty else {
                return NativeChangeBatch(changes: [], hasMore: false)
            }
            let next = pendingBatches.removeFirst()
            return NativeChangeBatch(
                changes: next.changes,
                hasMore: next.hasMore || !pendingBatches.isEmpty,
                approxBytes: next.approxBytes
            )
        }
    }

    func setActiveSurface(_ surface: NativeClientSurface) {
        lock.withLock { activeSurfaces.append(surface) }
    }

    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot {
        FfiBoundaryMetricsSnapshot(
            rustInternalEventsTotal: 42,
            ffiDrainBatchesTotal: 3,
            ffiDrainItemsTotal: 5,
            ffiDrainBytesTotal: 1024,
            ffiWakeSignalsTotal: 2,
            ffiWakeSignalsCoalesced: 1,
            rpcRequestsSentTotal: UInt64(lock.withLock { recordedRPCs.count }),
            rpcResponsesReceivedTotal: UInt64(lock.withLock { recordedRPCs.count }),
            quiesceCount: 1,
            activeOpenConnections: 0,
            activeSurface: "workspace"
        )
    }

    func canonicalMethodName(_ method: String) -> String { method }

    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        let (shouldFail, handler, attempt) = lock.withLock {
            () -> (Bool, (@Sendable (String, PenOpenSocketRequest, Int) -> NativeChangeBatch?)?, Int) in
            if failingConnectEnvironments.contains(environmentID) { return (true, nil, 0) }
            openedSockets.append(request)
            let count = openedSockets.filter { $0.nodeID == request.nodeID }.count
            return (false, openSocketHandler, count)
        }
        if shouldFail {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        if let handler {
            if let customBatch = handler(environmentID, request, attempt) {
                triggerWake(with: customBatch)
            }
            return
        }
        // Mirror async Tokio `InternalPenSocketBridge::on_open` emitting `.socketStateChanged(connected)`.
        triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
    }

    func closeManagedSocket(socketID: String, reason: String) {
        lock.withLock { closedSockets.append(socketID) }
    }

    func sendRawText(socketID: String, text: String) throws {
        lock.withLock { rawFramesSent.append((socketID, text)) }
    }

    func sendRpcRequest(
        socketID: String,
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64?
    ) throws -> String {
        // Mirror `crates/goat2-client-core/src/rpc/host_ws.rs:27-34`: reject reserved envelope keys in paramsJSON!
        if let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) {
            for reserved in ["type", "reqId", "clientRequestId", "subId"] where obj[reserved] != nil {
                throw GoatCoreError.rpcFailure(message: "params must not override reserved wire envelope field '\(reserved)'")
            }
        }
        let (reqID, responder) = lock.withLock { () -> (String, (@Sendable (String, String) -> (ok: Bool, resultJSON: String?, error: String?))?) in
            nextReqSeq += 1
            let id = "req-\(nextReqSeq)"
            recordedRPCs.append(RecordedRPC(
                environmentID: environmentID, socketID: socketID, method: method,
                paramsJSON: paramsJSON, clientRequestID: clientRequestID
            ))
            return (id, rpcResponder)
        }
        if let responder {
            let reply = responder(method, paramsJSON)
            triggerWake(with: NativeChangeBatch(
                changes: [.rpcResponseReceived(
                    environmentID: environmentID, requestID: reqID, ok: reply.ok,
                    resultJSON: reply.resultJSON, errorCode: reply.ok ? nil : "500", errorMessage: reply.error
                )],
                hasMore: false
            ))
        }
        return reqID
    }

    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        lock.withLock { subscribedTopics.append((environmentID, topic, paramsJSON)) }
    }

    func newPhoneIdentity() throws -> PenPhoneIdentityRecord {
        let idx = lock.withLock { () -> Int in
            newIdentityCount += 1
            return newIdentityCount
        }
        return PenPhoneIdentityRecord(
            noiseKeyB64: "bG9jYWxub2lzZWtleQ-\(idx)",
            noisePubB64: "bm9pc2VwdWI-\(idx)",
            signPubB64: "c2lnbnB1Yg-\(idx)"
        )
    }

    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        PenPhoneIdentityRecord(noiseKeyB64: noiseKeyB64, noisePubB64: "bm9pc2VwdWI", signPubB64: "c2lnbnB1Yg")
    }

    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord {
        let (index, responder) = lock.withLock { () -> (Int, (@Sendable (PenPairingDialRequest, Int) throws -> PenPairingOpenedRecord)?) in
            pairOpenRequests.append(request)
            return (pairOpenRequests.count, pairOpenResponder)
        }
        if let responder {
            return try responder(request, index)
        }
        return PenPairingOpenedRecord(handleID: "pair-\(index)", sasCode: index == 1 ? "123456" : String(format: "%06d", 100000 + index))
    }

    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
        lock.withLock { inboundFrameHandler = handler }
    }

    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        lock.withLock { socketCloseDetailHandler = handler }
    }

    func emitInboundFrame(environmentID: String, socketID: String, rawJSON: String) {
        if let pong = LiveGoatCoreClientFrames.buildPongReplyIfPing(rawJSON) {
            try? sendRawText(socketID: socketID, text: pong)
        }
        let handler = lock.withLock { inboundFrameHandler }
        handler?(environmentID, socketID, rawJSON)
    }

    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        lock.withLock { pairHttpCalls.append((method, path, bodyText)) }
        if let byHandle = lock.withLock({ pairHttpByHandleResponder }) {
            return try byHandle(handleID, method, path, bodyText)
        }
        if let responder = lock.withLock({ pairHttpResponder }) {
            return responder(method, path, bodyText)
        }
        if method == "POST" {
            return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
        }
        return PenPairingHttpResponse(status: 200, bodyText: "{\"deviceId\":\"dev-1\",\"environmentId\":\"env-mbp\",\"label\":\"MacBook Pro\"}")
    }

    func pairClose(handleID: String) {
        lock.withLock { closedPairingHandles.append(handleID) }
    }

    func shellSummary() -> NativeShellSummaryRecord? {
        lock.withLock { shellSummaryResult }
    }

    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        lock.withLock {
            guard let environmentID else { return shellCards }
            return shellCards.filter { $0.environmentID == environmentID }
        }
    }

    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        lock.withLock {
            guard let environmentID else { return activityItems }
            return activityItems.filter { $0.environmentID == environmentID }
        }
    }

    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        lock.withLock { markdownOverride }
    }

    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
        kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        let rec = NativeOutboxEntryRecord(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
            scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, status: "queued"
        )
        lock.withLock { outboxEntries.append(rec) }
        return rec
    }

    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        lock.withLock {
            outboxEntries.filter {
                $0.environmentID == environmentID && (scopeID.isEmpty || $0.scopeID == scopeID)
            }
        }
    }

    func penHttpUpload(
        request: PenHttpUploadRequest,
        progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpUploadRequest) throws -> PenHttpUploadResponse)? in
            recordedPenHttpUploads.append(request)
            return penHttpUploadHandler
        }
        progress(100, 100)
        if let handler {
            return try handler(request)
        }
        return PenHttpUploadResponse(status: 204, contentType: "application/json", body: "")
    }

    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest) throws -> PenHttpUploadResponse)? in
            recordedPenHttpRequests.append(request)
            return penHttpRequestHandler
        }
        if let handler {
            return try handler(request)
        }
        return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
    }

    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest, Data) throws -> PenHttpUploadResponse)? in
            recordedPenHttpBinaryUploads.append((request, body))
            return penHttpBinaryUploadHandler
        }
        if let handler {
            return try handler(request, body)
        }
        return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
    }

    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest, UInt64) throws -> PenHttpBinaryResponse)? in
            recordedPenHttpFetches.append(request)
            return penHttpFetchHandler
        }
        if let handler {
            return try handler(request, maxBytes)
        }
        return PenHttpBinaryResponse(status: 404, contentType: "application/octet-stream", data: Data())
    }

    func ackOutboxDelivered(clientRequestID: String) throws {
        lock.withLock { outboxEntries.removeAll { $0.clientRequestID == clientRequestID } }
    }

    func cancelOutbox(entryID: String) throws -> Bool {
        lock.withLock { outboxEntries.removeAll { $0.entryID == entryID } }
        return true
    }

    func retryOutbox(entryID: String) throws -> Bool { true }
    func pauseWrites() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 1, openConnections: 1) }

    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        if lock.withLock({ throwOnQuiesce }) {
            throw GoatCoreError.rpcFailure(message: "quiesce failed")
        }
        return lock.withLock { quiesceReport }
    }

    func willEnterForeground() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 2, openConnections: 0) }
    func didBecomeActive() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 2, openConnections: 0) }
    func trimMemory() -> NativeTrimReport { NativeTrimReport(freedBytes: 512) }
}

final class InMemoryKeychainForRealHub: KeychainStorageBackend, @unchecked Sendable {
    private let lock = NSLock()
    var values: [String: Data] = [:]

    private func slot(_ service: String, _ account: Data) -> String {
        "\(service)::\(String(decoding: account, as: UTF8.self))"
    }

    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
        lock.withLock {
            if let data = values[slot(query.service, query.accountData)] { return .found(data) }
            return .notFound
        }
    }

    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock { values[slot(item.service, item.accountData)] = item.valueData }
        return errSecSuccess
    }

    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            let key = slot(item.service, item.accountData)
            if values[key] != nil { return errSecDuplicateItem }
            values[key] = item.valueData
            return errSecSuccess
        }
    }

    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        lock.withLock { _ = values.removeValue(forKey: slot(query.service, query.accountData)) }
        return errSecSuccess
    }
}

final class MutableProtectedDataProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var available: Bool
    private var handlers: [@Sendable () -> Void] = []

    init(initial: Bool) { self.available = initial }

    var isProtectedDataAvailable: Bool {
        lock.withLock { available }
    }

    func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
        lock.withLock { handlers.append(handler) }
        return NSObject()
    }

    func unlock() {
        let callbacks = lock.withLock { () -> [@Sendable () -> Void] in
            available = true
            return handlers
        }
        for cb in callbacks { cb() }
    }
}

final class NoOpBgTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
    func end(_ taskID: Int) {}
}
