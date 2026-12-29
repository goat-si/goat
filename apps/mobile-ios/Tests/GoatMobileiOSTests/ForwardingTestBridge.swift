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
}
