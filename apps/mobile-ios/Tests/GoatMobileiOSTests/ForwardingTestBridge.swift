import Foundation

@testable import GoatMobileiOSCore

/// A bridge spy keeps its own fake and implements only the operations it intercepts.
/// Optional bridge hooks stay on each spy so omitted hooks keep their production defaults.
protocol ForwardingTestBridge: NativeClientBridgeProtocol {
    var inner: FakeNativeClientBridge { get }
}

extension ForwardingTestBridge {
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
        try inner.queryShellCards(environmentID: environmentID, limit: limit)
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
    func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
    func compiledRelays() -> [String] { inner.compiledRelays() }
    func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
        inner.setInboundFrameHandler(handler)
    }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        inner.setSocketCloseDetailHandler(handler)
    }
    func penHttpUpload(
        request: PenHttpUploadRequest, progress: @escaping @Sendable (UInt64, UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        try await inner.penHttpUpload(request: request, progress: progress)
    }
    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
        try await inner.penHttpRequest(request: request)
    }
    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
        try await inner.penHttpUploadBytes(request: request, body: body)
    }
    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
        try await inner.penHttpFetchData(request: request, maxBytes: maxBytes)
    }
}


protocol BaseForwardingTestBridge: NativeClientBridgeProtocol {
    var base: FakeNativeClientBridge { get }
}

extension BaseForwardingTestBridge {
    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try base.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { base.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { base.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { base.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { base.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { base.canonicalMethodName(method) }

    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        try base.openManagedSocket(environmentID: environmentID, request: request)
    }

    func closeManagedSocket(socketID: String, reason: String) { base.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRawText(socketID: String, text: String) throws { try base.sendRawText(socketID: socketID, text: text) }

    func sendRpcRequest(
        socketID: String, environmentID: String, method: String,
        paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
    ) throws -> String {
        try base.sendRpcRequest(
            socketID: socketID, environmentID: environmentID, method: method,
            paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
        )
    }

    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        try base.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
    }

    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try base.newPhoneIdentity() }

    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        try base.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
    }

    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try base.pairOpen(request: request) }

    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try base.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }

    func pairClose(handleID: String) { base.pairClose(handleID: handleID) }

    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        try base.queryShellCards(environmentID: environmentID, limit: limit)
    }

    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        try base.listActivityItems(environmentID: environmentID)
    }

    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        base.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
    }

    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String,
        scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        try base.enqueueOutbox(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
            scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
        )
    }

    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        try base.listOutbox(environmentID: environmentID, scopeID: scopeID)
    }

    func ackOutboxDelivered(clientRequestID: String) throws { try base.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try base.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try base.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { base.pauseWrites() }

    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        try base.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
    }

    func willEnterForeground() -> NativeLifecycleReport { base.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { base.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { base.trimMemory() }
    func cancelRpcRequest(requestID: String) { base.cancelRpcRequest(requestID: requestID) }
    func compiledRelays() -> [String] { base.compiledRelays() }
    func shellSummary() -> NativeShellSummaryRecord? { base.shellSummary() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
        base.setInboundFrameHandler(handler)
    }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        base.setSocketCloseDetailHandler(handler)
    }
    func penHttpUpload(
        request: PenHttpUploadRequest, progress: @escaping @Sendable (UInt64, UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        try await base.penHttpUpload(request: request, progress: progress)
    }
    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
        try await base.penHttpRequest(request: request)
    }
    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
        try await base.penHttpUploadBytes(request: request, body: body)
    }
    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
        try await base.penHttpFetchData(request: request, maxBytes: maxBytes)
    }
}


struct TestRecordedOutboxFailure: Equatable {
    let entryID: String
    let clientRequestID: String
    let environmentID: String
    let socketGeneration: UInt64
    let error: String
    let permanent: Bool
}

final class TestOutboxFailureRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var failures: [TestRecordedOutboxFailure] = []

    var recordedFailures: [TestRecordedOutboxFailure] { lock.withLock { failures } }

    func record(
        entryID: String, clientRequestID: String, environmentID: String, socketGeneration: UInt64,
        error: String, permanent: Bool, in bridge: FakeNativeClientBridge
    ) {
        lock.withLock {
            failures.append(TestRecordedOutboxFailure(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
                socketGeneration: socketGeneration, error: error, permanent: permanent
            ))
        }
        bridge.outboxEntries = bridge.outboxEntries.map { rec in
            guard rec.entryID == entryID else { return rec }
            return NativeOutboxEntryRecord(
                entryID: rec.entryID, clientRequestID: rec.clientRequestID, environmentID: rec.environmentID,
                scopeID: rec.scopeID, kind: rec.kind, payloadJSON: rec.payloadJSON,
                status: permanent ? "failed_permanent" : "retry_scheduled", lastError: error,
                createdAtMs: rec.createdAtMs, attachmentPathCount: rec.attachmentPathCount
            )
        }
    }
}
