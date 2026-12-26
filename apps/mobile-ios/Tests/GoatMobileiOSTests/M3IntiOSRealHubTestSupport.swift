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
        var timeoutMs: UInt64?
    }

    private struct State {
        var wakeCallback: (@Sendable () -> Void)?
        var pendingBatches: [NativeChangeBatch] = []
        var openedSockets: [PenOpenSocketRequest] = []
        var failingConnectEnvironments: Set<String> = []
        var openSocketHandler: (@Sendable (_ environmentID: String, _ request: PenOpenSocketRequest, _ attempt: Int) -> NativeChangeBatch?)?
        var closedSockets: [String] = []
        var rawFramesSent: [(socketID: String, text: String)] = []
        var beforeSend: (@Sendable (_ type: String, _ isTopic: Bool) throws -> Void)?
        var rawTextBeingSent = ""
        var subscribedTopics: [(environmentID: String, topic: String, paramsJSON: String?)] = []
        var cardsRequests: [(socketID: String, cursor: String?, paramsJSON: String?)] = []
        var recordedRPCs: [RecordedRPC] = []
        var pairHttpCalls: [(method: String, path: String, body: String?)] = []
        var closedPairingHandles: [String] = []
        var rpcResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?))?
        var rpcStructuredResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?))?
        var onRawText: (@Sendable (_ socketID: String, _ text: String) -> Void)?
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
        var onShellSummary: (@Sendable () -> Void)?
        var activityItems: [NativeActivityItemRecord] = []
        var markdownOverride: String?
        var outboxEntries: [NativeOutboxEntryRecord] = []
        var outboxReadError: GoatCoreError?
        var activeSurfaces: [NativeClientSurface] = []
        var pairOpenRequests: [PenPairingDialRequest] = []
        var newIdentityCount = 0
        var inboundFrameHandler: (@Sendable (String, String, String) -> Void)?
        var socketCloseDetailHandler: (@Sendable (String, String, UInt16, String, String?) -> Void)?
        var quiesceReport = NativeQuiesceReport(totalOpenConnectionsAfter: 0, safeToSuspend: true)
        var throwOnQuiesce = false
        var nextReqSeq = 0
    }

    private let lock = NSLock()
    private var state = State()
    /// A phone key of 32 real bytes, for tests that sign or compare it. Set before use.
    nonisolated(unsafe) var identityNoisePubB64: String?

    var wakeCallback: (@Sendable () -> Void)? {
        get { lock.withLock { state.wakeCallback } }
        set { lock.withLock { state.wakeCallback = newValue } }
    }
    var pendingBatches: [NativeChangeBatch] {
        get { lock.withLock { state.pendingBatches } }
        set { lock.withLock { state.pendingBatches = newValue } }
    }
    var openedSockets: [PenOpenSocketRequest] {
        get { lock.withLock { state.openedSockets } }
        set { lock.withLock { state.openedSockets = newValue } }
    }
    var failingConnectEnvironments: Set<String> {
        get { lock.withLock { state.failingConnectEnvironments } }
        set { lock.withLock { state.failingConnectEnvironments = newValue } }
    }
    /// Optional per-attempt override for `openManagedSocket` so tests can simulate `4404` closes before success.
    var openSocketHandler: (@Sendable (_ environmentID: String, _ request: PenOpenSocketRequest, _ attempt: Int) -> NativeChangeBatch?)? {
        get { lock.withLock { state.openSocketHandler } }
        set { lock.withLock { state.openSocketHandler = newValue } }
    }
    var closedSockets: [String] {
        get { lock.withLock { state.closedSockets } }
        set { lock.withLock { state.closedSockets = newValue } }
    }
    var rawFramesSent: [(socketID: String, text: String)] {
        get { lock.withLock { state.rawFramesSent } }
        set { lock.withLock { state.rawFramesSent = newValue } }
    }
    var cardsRequests: [(socketID: String, cursor: String?, paramsJSON: String?)] { lock.withLock { state.cardsRequests } }
    /// The ID a host answers the last first page with. The core gives a topic its ID, so any other one stands for it here.
    var cardsSubID: String {
        rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text)?["subId"] as? String }
            .last { $0.hasPrefix("cards-upgrade-") } ?? "sub-cards"
    }
    /// Runs on the sending thread before a frame or topic goes out. When it throws, the send fails and is not recorded.
    var beforeSend: (@Sendable (_ type: String, _ isTopic: Bool) throws -> Void)? {
        get { lock.withLock { state.beforeSend } }
        set { lock.withLock { state.beforeSend = newValue } }
    }
    /// The frame that `beforeSend` runs for.
    var rawTextBeingSent: String { lock.withLock { state.rawTextBeingSent } }
    var subscribedTopics: [(environmentID: String, topic: String, paramsJSON: String?)] {
        get { lock.withLock { state.subscribedTopics } }
        set { lock.withLock { state.subscribedTopics = newValue } }
    }
    var recordedRPCs: [RecordedRPC] {
        get { lock.withLock { state.recordedRPCs } }
        set { lock.withLock { state.recordedRPCs = newValue } }
    }
    var pairHttpCalls: [(method: String, path: String, body: String?)] {
        get { lock.withLock { state.pairHttpCalls } }
        set { lock.withLock { state.pairHttpCalls = newValue } }
    }
    var closedPairingHandles: [String] {
        get { lock.withLock { state.closedPairingHandles } }
        set { lock.withLock { state.closedPairingHandles = newValue } }
    }
    var rpcResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?))? {
        get { lock.withLock { state.rpcResponder } }
        set { lock.withLock { state.rpcResponder = newValue } }
    }
    var rpcStructuredResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?))? {
        get { lock.withLock { state.rpcStructuredResponder } }
        set { lock.withLock { state.rpcStructuredResponder = newValue } }
    }
    var pairHttpResponder: (@Sendable (_ method: String, _ path: String, _ body: String?) -> PenPairingHttpResponse)? {
        get { lock.withLock { state.pairHttpResponder } }
        set { lock.withLock { state.pairHttpResponder = newValue } }
    }
    /// Sees every frame that is sent as it is, such as the question whether the host is still there.
    var onRawText: (@Sendable (_ socketID: String, _ text: String) -> Void)? {
        get { lock.withLock { state.onRawText } }
        set { lock.withLock { state.onRawText = newValue } }
    }
    var pairHttpByHandleResponder: (@Sendable (_ handleID: String, _ method: String, _ path: String, _ body: String?) throws -> PenPairingHttpResponse)? {
        get { lock.withLock { state.pairHttpByHandleResponder } }
        set { lock.withLock { state.pairHttpByHandleResponder = newValue } }
    }
    var pairOpenResponder: (@Sendable (_ request: PenPairingDialRequest, _ index: Int) throws -> PenPairingOpenedRecord)? {
        get { lock.withLock { state.pairOpenResponder } }
        set { lock.withLock { state.pairOpenResponder = newValue } }
    }
    var recordedPenHttpUploads: [PenHttpUploadRequest] {
        get { lock.withLock { state.recordedPenHttpUploads } }
        set { lock.withLock { state.recordedPenHttpUploads = newValue } }
    }
    var penHttpUploadHandler: (@Sendable (_ request: PenHttpUploadRequest) throws -> PenHttpUploadResponse)? {
        get { lock.withLock { state.penHttpUploadHandler } }
        set { lock.withLock { state.penHttpUploadHandler = newValue } }
    }
    var recordedPenHttpRequests: [PenHttpRequest] {
        get { lock.withLock { state.recordedPenHttpRequests } }
        set { lock.withLock { state.recordedPenHttpRequests = newValue } }
    }
    var penHttpRequestHandler: (@Sendable (_ request: PenHttpRequest) throws -> PenHttpUploadResponse)? {
        get { lock.withLock { state.penHttpRequestHandler } }
        set { lock.withLock { state.penHttpRequestHandler = newValue } }
    }
    var recordedPenHttpBinaryUploads: [(request: PenHttpRequest, body: Data)] {
        get { lock.withLock { state.recordedPenHttpBinaryUploads } }
        set { lock.withLock { state.recordedPenHttpBinaryUploads = newValue } }
    }
    var penHttpBinaryUploadHandler: (@Sendable (_ request: PenHttpRequest, _ body: Data) throws -> PenHttpUploadResponse)? {
        get { lock.withLock { state.penHttpBinaryUploadHandler } }
        set { lock.withLock { state.penHttpBinaryUploadHandler = newValue } }
    }
    var recordedPenHttpFetches: [PenHttpRequest] {
        get { lock.withLock { state.recordedPenHttpFetches } }
        set { lock.withLock { state.recordedPenHttpFetches = newValue } }
    }
    var penHttpFetchHandler: (@Sendable (_ request: PenHttpRequest, _ maxBytes: UInt64) throws -> PenHttpBinaryResponse)? {
        get { lock.withLock { state.penHttpFetchHandler } }
        set { lock.withLock { state.penHttpFetchHandler = newValue } }
    }
    var shellCards: [NativeShellCardRecord] {
        get { lock.withLock { state.shellCards } }
        set { lock.withLock { state.shellCards = newValue } }
    }
    /// Runs once, in the middle of a workspace snapshot that asks for the counts of offline computers.
    var onShellSummary: (@Sendable () -> Void)? {
        get { lock.withLock { state.onShellSummary } }
        set { lock.withLock { state.onShellSummary = newValue } }
    }
    var shellSummaryResult: NativeShellSummaryRecord? {
        get { lock.withLock { state.shellSummaryResult } }
        set { lock.withLock { state.shellSummaryResult = newValue } }
    }
    var activityItems: [NativeActivityItemRecord] {
        get { lock.withLock { state.activityItems } }
        set { lock.withLock { state.activityItems = newValue } }
    }
    var markdownOverride: String? {
        get { lock.withLock { state.markdownOverride } }
        set { lock.withLock { state.markdownOverride = newValue } }
    }
    var outboxEntries: [NativeOutboxEntryRecord] {
        get { lock.withLock { state.outboxEntries } }
        set { lock.withLock { state.outboxEntries = newValue } }
    }
    var outboxReadError: GoatCoreError? {
        get { lock.withLock { state.outboxReadError } }
        set { lock.withLock { state.outboxReadError = newValue } }
    }
    var activeSurfaces: [NativeClientSurface] {
        get { lock.withLock { state.activeSurfaces } }
        set { lock.withLock { state.activeSurfaces = newValue } }
    }
    var pairOpenRequests: [PenPairingDialRequest] {
        get { lock.withLock { state.pairOpenRequests } }
        set { lock.withLock { state.pairOpenRequests = newValue } }
    }
    var newIdentityCount: Int {
        get { lock.withLock { state.newIdentityCount } }
        set { lock.withLock { state.newIdentityCount = newValue } }
    }
    var inboundFrameHandler: (@Sendable (String, String, String) -> Void)? {
        get { lock.withLock { state.inboundFrameHandler } }
        set { lock.withLock { state.inboundFrameHandler = newValue } }
    }
    var socketCloseDetailHandler: (@Sendable (String, String, UInt16, String, String?) -> Void)? {
        get { lock.withLock { state.socketCloseDetailHandler } }
        set { lock.withLock { state.socketCloseDetailHandler = newValue } }
    }
    var quiesceReport: NativeQuiesceReport {
        get { lock.withLock { state.quiesceReport } }
        set { lock.withLock { state.quiesceReport = newValue } }
    }
    var throwOnQuiesce: Bool {
        get { lock.withLock { state.throwOnQuiesce } }
        set { lock.withLock { state.throwOnQuiesce = newValue } }
    }
    var nextReqSeq: Int {
        get { lock.withLock { state.nextReqSeq } }
        set { lock.withLock { state.nextReqSeq = newValue } }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 {
        lock.withLock { state.wakeCallback = onWake }
        return 1
    }

    func unsubscribeWake(token: UInt64) {
        lock.withLock { state.wakeCallback = nil }
    }

    func triggerWake(with batch: NativeChangeBatch) {
        let cb = lock.withLock { () -> (@Sendable () -> Void)? in
            state.pendingBatches.append(batch)
            return state.wakeCallback
        }
        cb?()
    }

    func drainChanges(maxItems: UInt32) -> NativeChangeBatch {
        lock.withLock {
            guard !state.pendingBatches.isEmpty else {
                return NativeChangeBatch(changes: [], hasMore: false)
            }
            let next = state.pendingBatches.removeFirst()
            return NativeChangeBatch(
                changes: next.changes,
                hasMore: next.hasMore || !state.pendingBatches.isEmpty,
                approxBytes: next.approxBytes
            )
        }
    }

    func setActiveSurface(_ surface: NativeClientSurface) {
        lock.withLock { state.activeSurfaces.append(surface) }
    }

    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot {
        let rpcCount = UInt64(lock.withLock { state.recordedRPCs.count })
        return FfiBoundaryMetricsSnapshot(
            rustInternalEventsTotal: 42,
            ffiDrainBatchesTotal: 3,
            ffiDrainItemsTotal: 5,
            ffiDrainBytesTotal: 1024,
            ffiWakeSignalsTotal: 2,
            ffiWakeSignalsCoalesced: 1,
            rpcRequestsSentTotal: rpcCount,
            rpcResponsesReceivedTotal: rpcCount,
            quiesceCount: 1,
            activeOpenConnections: 0,
            activeSurface: "workspace"
        )
    }

    func canonicalMethodName(_ method: String) -> String { method }

    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        let (shouldFail, handler, attempt) = lock.withLock {
            () -> (Bool, (@Sendable (String, PenOpenSocketRequest, Int) -> NativeChangeBatch?)?, Int) in
            if state.failingConnectEnvironments.contains(environmentID) { return (true, nil, 0) }
            state.openedSockets.append(request)
            let count = state.openedSockets.filter { $0.nodeID == request.nodeID }.count
            return (false, state.openSocketHandler, count)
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
        lock.withLock { state.closedSockets.append(socketID) }
    }

    func sendRawText(socketID: String, text: String) throws {
        if let beforeSend {
            lock.withLock { state.rawTextBeingSent = text }
            try beforeSend(LiveGoatCoreClientProjections.parseJSONObject(text)?["type"] as? String ?? "", false)
        }
        let handler = lock.withLock { () -> (@Sendable (String, String) -> Void)? in
            state.rawFramesSent.append((socketID, text))
            return state.onRawText
        }
        handler?(socketID, text)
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
        let (reqID, structuredResponder, responder) = lock.withLock {
            () -> (
                String,
                (@Sendable (String, String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?))?,
                (@Sendable (String, String) -> (ok: Bool, resultJSON: String?, error: String?))?
            ) in
            state.nextReqSeq += 1
            let id = "req-\(state.nextReqSeq)"
            state.recordedRPCs.append(RecordedRPC(
                environmentID: environmentID, socketID: socketID, method: method,
                paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
            ))
            return (id, state.rpcStructuredResponder, state.rpcResponder)
        }
        if let structuredResponder {
            let reply = structuredResponder(method, paramsJSON)
            triggerWake(with: NativeChangeBatch(
                changes: [.rpcResponseReceived(
                    environmentID: environmentID, requestID: reqID, ok: reply.ok,
                    resultJSON: reply.resultJSON,
                    errorCode: reply.ok ? nil : (reply.errorCode ?? "500"),
                    errorMessage: reply.error
                )],
                hasMore: false
            ))
        } else if let responder {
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
        try beforeSend?(topic, true)
        lock.withLock {
            state.subscribedTopics.append((environmentID, topic, paramsJSON))
            if topic == "subscribe_cards" { state.cardsRequests.append((socketID, cursor, paramsJSON)) }
        }
    }

    func newPhoneIdentity() throws -> PenPhoneIdentityRecord {
        let idx = lock.withLock { () -> Int in
            state.newIdentityCount += 1
            return state.newIdentityCount
        }
        return PenPhoneIdentityRecord(
            noiseKeyB64: "bG9jYWxub2lzZWtleQ-\(idx)",
            noisePubB64: identityNoisePubB64 ?? "bm9pc2VwdWI-\(idx)",
            signPubB64: "c2lnbnB1Yg-\(idx)"
        )
    }

    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        PenPhoneIdentityRecord(noiseKeyB64: noiseKeyB64, noisePubB64: identityNoisePubB64 ?? "bm9pc2VwdWI", signPubB64: "c2lnbnB1Yg")
    }

    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord {
        let (index, responder) = lock.withLock { () -> (Int, (@Sendable (PenPairingDialRequest, Int) throws -> PenPairingOpenedRecord)?) in
            state.pairOpenRequests.append(request)
            return (state.pairOpenRequests.count, state.pairOpenResponder)
        }
        if let responder {
            return try responder(request, index)
        }
        return PenPairingOpenedRecord(handleID: "pair-\(index)", sasCode: index == 1 ? "123456" : String(format: "%06d", 100000 + index))
    }

    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
        lock.withLock { state.inboundFrameHandler = handler }
    }

    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        lock.withLock { state.socketCloseDetailHandler = handler }
    }

    func emitInboundFrame(environmentID: String, socketID: String, rawJSON: String) {
        if let pong = LiveGoatCoreClientFrames.buildPongReplyIfPing(rawJSON) {
            try? sendRawText(socketID: socketID, text: pong)
        }
        let handler = lock.withLock { state.inboundFrameHandler }
        handler?(environmentID, socketID, rawJSON)
    }

    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        let (byHandle, responder) = lock.withLock { () -> (
            (@Sendable (String, String, String, String?) throws -> PenPairingHttpResponse)?,
            (@Sendable (String, String, String?) -> PenPairingHttpResponse)?
        ) in
            state.pairHttpCalls.append((method, path, bodyText))
            return (state.pairHttpByHandleResponder, state.pairHttpResponder)
        }
        if let byHandle {
            return try byHandle(handleID, method, path, bodyText)
        }
        if let responder {
            return responder(method, path, bodyText)
        }
        if method == "POST" {
            return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
        }
        return PenPairingHttpResponse(status: 200, bodyText: "{\"deviceId\":\"dev-1\",\"environmentId\":\"env-mbp\",\"label\":\"MacBook Pro\"}")
    }

    func pairClose(handleID: String) {
        lock.withLock { state.closedPairingHandles.append(handleID) }
    }

    func shellSummary() -> NativeShellSummaryRecord? {
        let hook = lock.withLock { () -> (@Sendable () -> Void)? in
            defer { state.onShellSummary = nil }
            return state.onShellSummary
        }
        hook?()
        return lock.withLock { state.shellSummaryResult }
    }

    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        lock.withLock {
            guard let environmentID else { return state.shellCards }
            return state.shellCards.filter { $0.environmentID == environmentID }
        }
    }

    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        lock.withLock {
            guard let environmentID else { return state.activityItems }
            return state.activityItems.filter { $0.environmentID == environmentID }
        }
    }

    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        lock.withLock { state.markdownOverride }
    }

    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
        kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        let rec = NativeOutboxEntryRecord(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
            scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, status: "queued"
        )
        lock.withLock { state.outboxEntries.append(rec) }
        return rec
    }

    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        try lock.withLock {
            if let error = state.outboxReadError { throw error }
            return state.outboxEntries.filter {
                $0.environmentID == environmentID && (scopeID.isEmpty || $0.scopeID == scopeID)
            }
        }
    }

    func penHttpUpload(
        request: PenHttpUploadRequest,
        progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpUploadRequest) throws -> PenHttpUploadResponse)? in
            state.recordedPenHttpUploads.append(request)
            return state.penHttpUploadHandler
        }
        progress(100, 100)
        if let handler {
            return try handler(request)
        }
        return PenHttpUploadResponse(status: 204, contentType: "application/json", body: "")
    }

    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest) throws -> PenHttpUploadResponse)? in
            state.recordedPenHttpRequests.append(request)
            return state.penHttpRequestHandler
        }
        if let handler {
            return try handler(request)
        }
        return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
    }

    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest, Data) throws -> PenHttpUploadResponse)? in
            state.recordedPenHttpBinaryUploads.append((request, body))
            return state.penHttpBinaryUploadHandler
        }
        if let handler {
            return try handler(request, body)
        }
        return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
    }

    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest, UInt64) throws -> PenHttpBinaryResponse)? in
            state.recordedPenHttpFetches.append(request)
            return state.penHttpFetchHandler
        }
        if let handler {
            return try handler(request, maxBytes)
        }
        return PenHttpBinaryResponse(status: 404, contentType: "application/octet-stream", data: Data())
    }

    func ackOutboxDelivered(clientRequestID: String) throws {
        lock.withLock { state.outboxEntries.removeAll { $0.clientRequestID == clientRequestID } }
    }

    func cancelOutbox(entryID: String) throws -> Bool {
        lock.withLock {
            guard let index = state.outboxEntries.firstIndex(where: { $0.entryID == entryID }) else { return false }
            state.outboxEntries.remove(at: index)
            return true
        }
    }

    func retryOutbox(entryID: String) throws -> Bool {
        lock.withLock {
            guard let index = state.outboxEntries.firstIndex(where: { $0.entryID == entryID && $0.status == "failed" })
            else { return false }
            let old = state.outboxEntries[index]
            state.outboxEntries[index] = NativeOutboxEntryRecord(
                entryID: old.entryID, clientRequestID: old.clientRequestID, environmentID: old.environmentID,
                scopeID: old.scopeID, kind: old.kind, payloadJSON: old.payloadJSON, status: "queued",
                createdAtMs: old.createdAtMs
            )
            return true
        }
    }
    func pauseWrites() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 1, openConnections: 1) }

    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        if lock.withLock({ state.throwOnQuiesce }) {
            throw GoatCoreError.rpcFailure(message: "quiesce failed")
        }
        return lock.withLock { state.quiesceReport }
    }

    func willEnterForeground() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 2, openConnections: 0) }
    func didBecomeActive() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 2, openConnections: 0) }
    func trimMemory() -> NativeTrimReport { NativeTrimReport(freedBytes: 512) }
}

final class InMemoryKeychainForRealHub: KeychainStorageBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: Data] = [:]

    var values: [String: Data] {
        get { lock.withLock { storage } }
        set { lock.withLock { storage = newValue } }
    }

    private func slot(_ service: String, _ account: Data) -> String {
        "\(service)::\(String(decoding: account, as: UTF8.self))"
    }

    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
        lock.withLock {
            if let data = storage[slot(query.service, query.accountData)] { return .found(data) }
            return .notFound
        }
    }

    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock { storage[slot(item.service, item.accountData)] = item.valueData }
        return errSecSuccess
    }

    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            let key = slot(item.service, item.accountData)
            if storage[key] != nil { return errSecDuplicateItem }
            storage[key] = item.valueData
            return errSecSuccess
        }
    }

    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        lock.withLock { _ = storage.removeValue(forKey: slot(query.service, query.accountData)) }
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

extension FakeNativeClientBridge {
    /// What a host says first on every connection. The phone asks for cards after it.
    func sayHello(environmentID: String, socketID: String, capabilities: [String] = []) {
        emitInboundFrame(environmentID: environmentID, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "environmentId": environmentID, "hello": ["capabilities": capabilities],
        ]))
    }
}
