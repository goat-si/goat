import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Structured RPC refusal carrying the host's canonical `CommandError.reason` alongside its message
/// so live-view and workspace callers can classify refusals without relying on free-text matching.
struct LiveStructuredRPCError: Error, LocalizedError, Sendable {
    let reason: String
    let message: String

    var errorDescription: String? { message }
}

// MARK: - RS-6 HostRpcClientHandle Coordinator (`maxPendingPerEnv: 128`, Reconnect Replay & Error Mapping)

/// Replayed or registered stream subscription entry emitted by `HostRpcClientHandle`.
struct ReplayedHostSubscription: Equatable, Sendable {
    let subscriptionID: String?
    let scopeID: String
    let environmentID: String
    let topic: String
    let paramsJSON: String?
    let cursor: String?
    let payloadJSON: String?
}

/// Thread-safe Rust `HostRpcClientHandle` (`LANE-RS-6`) coordinator enforcing fair per-environment
/// pending RPC quotas (`maxPendingPerEnv: 128`), epoch-fenced socket attachment, reconnect
/// subscription replay (`replaySubscriptionsForEnvironment`), and redacted `FfiRpcError` mapping.
final class LiveHostRpcSessionCoordinator: @unchecked Sendable {
    static let defaultMaxPendingPerEnv: UInt32 = 128
    static let maxRetainedThreadSubscriptionsPerEnv = 4
    static let initialHostScopePrefix = "host-init::"
    static let threadScopePrefix = "thread::"

    private struct DesiredSubscription: Equatable {
        let scopeID: String
        let ffiScopeID: String
        let environmentID: String
        let topic: String
        let baseParamsJSON: String?
        let paramsJSON: String?
        var cursor: String?
    }

    private static func resolvedFFIScopeID(scopeID: String, environmentID: String, topic: String) -> String {
        if scopeID.utf8.count <= 128 { return scopeID }
        return UniFFINativeClientBridge.boundedSubscriptionScopeID(
            environmentID: environmentID,
            topic: topic,
            paramsJSON: scopeID
        )
    }

    let maxPendingPerEnv: UInt32
    private let lock = NSLock()
    #if canImport(GoatClientCore)
    private let ffiHandle: HostRpcClientHandle
    #endif
    private var attachmentEpochByEnv: [String: UInt64] = [:]
    private var activeSocketByEnv: [String: String] = [:]
    private var lastCloseCodeByEnv: [String: UInt16] = [:]
    private var revokedEnvs: Set<String> = []
    private var desiredSubscriptionsByEnv: [String: [DesiredSubscription]] = [:]
    private var desiredBySubID: [String: DesiredSubscription] = [:]
    private var pendingRequestIDsByEnv: [String: Set<String>] = [:]
    private var envByPendingRequestID: [String: String] = [:]
    private var quotaTokenByExternalRequestID: [String: (environmentID: String, token: String)] = [:]
    private var nextSeq: UInt64 = 0

    init(maxPendingPerEnv: UInt32 = LiveHostRpcSessionCoordinator.defaultMaxPendingPerEnv) {
        self.maxPendingPerEnv = max(1, maxPendingPerEnv)
        #if canImport(GoatClientCore)
        let defaults = GoatClientCore.defaultRpcSessionConfig()
        let config = FfiRpcSessionConfig(
            wireProtocol: .hostWs,
            maxFrameBytes: defaults.maxFrameBytes,
            maxPendingRequests: defaults.maxPendingRequests,
            maxPendingPerEnv: self.maxPendingPerEnv,
            maxActiveSubscriptions: defaults.maxActiveSubscriptions,
            defaultTimeoutMs: defaults.defaultTimeoutMs,
            maxTimeoutMs: defaults.maxTimeoutMs
        )
        self.ffiHandle = (try? HostRpcClientHandle.withConfig(config: config)) ?? HostRpcClientHandle()
        #endif
    }

    private static func nowMs() -> UInt64 {
        UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
    }

    @discardableResult
    func attachSocket(environmentID: String, socketID: String) throws -> (attachmentEpoch: UInt64, previousSocketID: String?) {
        try lock.withLock {
            guard !environmentID.isEmpty, !socketID.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Invalid RPC socket attachment parameters.")
            }
            revokedEnvs.remove(environmentID)
            return try attachSocketLocked(environmentID: environmentID, socketID: socketID)
        }
    }

    func beginPendingRequest(
        environmentID: String,
        socketID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String? = nil,
        timeoutMs: UInt64? = nil
    ) throws -> String {
        try lock.withLock {
            if revokedEnvs.contains(environmentID) {
                throw GoatCoreError.rpcFailure(message: "Session for this machine expired. Re-pair to reconnect.")
            }
            if activeSocketByEnv[environmentID] != socketID {
                _ = try attachSocketLocked(environmentID: environmentID, socketID: socketID)
            }
            let epoch = attachmentEpochByEnv[environmentID] ?? 1
            #if canImport(GoatClientCore)
            do {
                let frame = try ffiHandle.beginRequest(
                    spec: FfiRpcRequestSpec(
                        environmentId: environmentID,
                        method: method,
                        paramsJson: paramsJSON,
                        timeoutMs: timeoutMs
                    ),
                    socketId: socketID,
                    attachmentEpoch: epoch,
                    clientRequestId: clientRequestID,
                    nowMs: Self.nowMs()
                )
                let reqID = frame.requestId ?? "rpc-\(nextSeqLocked())"
                pendingRequestIDsByEnv[environmentID, default: []].insert(reqID)
                envByPendingRequestID[reqID] = environmentID
                return reqID
            } catch let ffiError as FfiRpcError {
                throw Self.mapFfiRpcError(ffiError)
            }
            #else
            _ = (method, paramsJSON, clientRequestID, timeoutMs, epoch)
            let active = pendingRequestIDsByEnv[environmentID] ?? []
            if active.count >= Int(maxPendingPerEnv) {
                throw GoatCoreError.rpcFailure(
                    message: "Host is busy (limit \(maxPendingPerEnv) pending requests). Please retry in a moment."
                )
            }
            let reqID = "rpc-\(nextSeqLocked())"
            pendingRequestIDsByEnv[environmentID, default: []].insert(reqID)
            envByPendingRequestID[reqID] = environmentID
            return reqID
            #endif
        }
    }

    func bindExternalRequestID(_ externalRequestID: String, environmentID: String, quotaToken: String) {
        lock.withLock {
            quotaTokenByExternalRequestID[externalRequestID] = (environmentID: environmentID, token: quotaToken)
        }
    }

    func completeExternalRequestID(_ externalRequestID: String) {
        let bound: (environmentID: String, token: String)? = lock.withLock {
            quotaTokenByExternalRequestID.removeValue(forKey: externalRequestID)
        }
        if let bound {
            completePendingRequest(environmentID: bound.environmentID, requestID: bound.token)
        }
    }

    func completePendingRequest(environmentID: String? = nil, requestID: String) {
        lock.withLock {
            let env = environmentID ?? envByPendingRequestID[requestID]
            envByPendingRequestID.removeValue(forKey: requestID)
            if let env {
                pendingRequestIDsByEnv[env]?.remove(requestID)
            }
            #if canImport(GoatClientCore)
            _ = try? ffiHandle.cancelRequest(requestId: requestID)
            #endif
        }
    }

    func hasRetainedSubscriptions(for environmentID: String) -> Bool {
        lock.withLock { !(desiredSubscriptionsByEnv[environmentID]?.isEmpty ?? true) }
    }

    @discardableResult
    func registerSubscription(
        scopeID: String,
        environmentID: String,
        socketID: String,
        topic: String,
        paramsJSON: String?,
        cursor: String? = nil
    ) throws -> ReplayedHostSubscription {
        try lock.withLock {
            if activeSocketByEnv[environmentID] != socketID {
                _ = try attachSocketLocked(environmentID: environmentID, socketID: socketID)
            }
            let effectiveParams = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(
                topic: topic,
                paramsJSON: paramsJSON,
                cursor: cursor
            )
            var list = desiredSubscriptionsByEnv.removeValue(forKey: environmentID) ?? []
            defer { desiredSubscriptionsByEnv[environmentID] = list }
            let stored: DesiredSubscription
            if let idx = list.firstIndex(where: { $0.scopeID == scopeID && $0.topic == topic && ($0.paramsJSON == effectiveParams || topic == "subscribe_cards") }) {
                let existing = list.remove(at: idx)
                let nextCursor = cursor ?? existing.cursor
                let nextBaseParams = paramsJSON ?? existing.baseParamsJSON
                let nextParams = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(
                    topic: topic,
                    paramsJSON: nextBaseParams,
                    cursor: nextCursor
                )
                stored = DesiredSubscription(
                    scopeID: existing.scopeID,
                    ffiScopeID: existing.ffiScopeID,
                    environmentID: existing.environmentID,
                    topic: existing.topic,
                    baseParamsJSON: nextBaseParams,
                    paramsJSON: nextParams,
                    cursor: nextCursor
                )
                list.append(stored)
            } else {
                if scopeID.hasPrefix(Self.threadScopePrefix) {
                    var threadIndices = list.indices.filter { list[$0].scopeID.hasPrefix(Self.threadScopePrefix) }
                    while threadIndices.count >= Self.maxRetainedThreadSubscriptionsPerEnv, let oldestIdx = threadIndices.first {
                        let evicted = list.remove(at: oldestIdx)
                        desiredBySubID = desiredBySubID.filter { $0.value.scopeID != evicted.scopeID }
                        #if canImport(GoatClientCore)
                        _ = try? ffiHandle.removeScope(scopeId: evicted.ffiScopeID)
                        #endif
                        threadIndices = list.indices.filter { list[$0].scopeID.hasPrefix(Self.threadScopePrefix) }
                    }
                }
                let ffiScope = Self.resolvedFFIScopeID(scopeID: scopeID, environmentID: environmentID, topic: topic)
                stored = DesiredSubscription(
                    scopeID: scopeID,
                    ffiScopeID: ffiScope,
                    environmentID: environmentID,
                    topic: topic,
                    baseParamsJSON: paramsJSON,
                    paramsJSON: effectiveParams,
                    cursor: cursor
                )
                list.append(stored)
            }

            let epoch = attachmentEpochByEnv[environmentID] ?? 1
            #if canImport(GoatClientCore)
            do {
                let frame = try ffiHandle.subscribe(
                    scopeId: stored.ffiScopeID,
                    socketId: socketID,
                    attachmentEpoch: epoch,
                    topic: FfiStreamTopic(environmentId: environmentID, topic: topic, cursor: stored.cursor),
                    paramsJson: stored.paramsJSON
                )
                if let subID = frame.subscriptionId {
                    desiredBySubID[subID] = stored
                }
                return ReplayedHostSubscription(
                    subscriptionID: frame.subscriptionId,
                    scopeID: scopeID,
                    environmentID: environmentID,
                    topic: topic,
                    paramsJSON: stored.paramsJSON,
                    cursor: stored.cursor,
                    payloadJSON: frame.payloadJson
                )
            } catch let ffiError as FfiRpcError {
                throw Self.mapFfiRpcError(ffiError)
            }
            #else
            let subID = "sub-\(nextSeqLocked())"
            desiredBySubID[subID] = stored
            _ = epoch
            return ReplayedHostSubscription(
                subscriptionID: subID,
                scopeID: scopeID,
                environmentID: environmentID,
                topic: topic,
                paramsJSON: stored.paramsJSON,
                cursor: stored.cursor,
                payloadJSON: nil
            )
            #endif
        }
    }

    /// Updates the retained cursor for `(environmentID, topic)` (e.g. `subscribe_cards` on
    /// `cards_caught_up` or clearing to `nil` on `cards_reset`) and recomputes sanitized params
    /// so reconnect replay sends `after: <cursor>` without `projectPage` (or restores `projectPage`
    /// when cleared to `nil`).
    func updateSubscriptionCursor(environmentID: String, topic: String, cursor: String?) {
        lock.withLock {
            guard var list = desiredSubscriptionsByEnv.removeValue(forKey: environmentID) else { return }
            defer { desiredSubscriptionsByEnv[environmentID] = list }
            for idx in list.indices where list[idx].topic == topic {
                let existing = list[idx]
                let nextParams = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(
                    topic: topic,
                    paramsJSON: existing.baseParamsJSON ?? existing.paramsJSON,
                    cursor: cursor
                )
                let updated = DesiredSubscription(
                    scopeID: existing.scopeID,
                    ffiScopeID: existing.ffiScopeID,
                    environmentID: existing.environmentID,
                    topic: existing.topic,
                    baseParamsJSON: existing.baseParamsJSON,
                    paramsJSON: nextParams,
                    cursor: cursor
                )
                list[idx] = updated
                for (subID, meta) in desiredBySubID where meta.scopeID == existing.scopeID && meta.topic == topic {
                    desiredBySubID[subID] = updated
                }
            }
        }
    }

    func replaySubscriptionsForEnvironment(
        environmentID: String,
        socketID: String
    ) throws -> [ReplayedHostSubscription] {
        try lock.withLock {
            if activeSocketByEnv[environmentID] != socketID {
                _ = try attachSocketLocked(environmentID: environmentID, socketID: socketID)
            }
            let epoch = attachmentEpochByEnv[environmentID] ?? 1
            let retained = desiredSubscriptionsByEnv[environmentID] ?? []
            #if canImport(GoatClientCore)
            do {
                let frames = try ffiHandle.replaySubscriptionsForEnvironment(
                    environmentId: environmentID,
                    socketId: socketID,
                    attachmentEpoch: epoch
                )
                var out: [ReplayedHostSubscription] = []
                out.reserveCapacity(max(frames.count, retained.count))
                for frame in frames {
                    let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(frame.payloadJson)
                    let wireTopic = (parsedRoot?["type"] as? String) ?? ""
                    let wireThreadID = parsedRoot?["threadId"] as? String
                    let wireMachineNodeID = (parsedRoot?["machine"] as? [String: Any])?["nodeId"] as? String
                    let meta = frame.subscriptionId.flatMap { desiredBySubID[$0] }
                        ?? retained.first(where: { item in
                            guard item.topic == wireTopic else { return false }
                            if wireTopic == "subscribe_thread" {
                                guard let wireThreadID,
                                      let itemParams = item.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
                                      (itemParams["threadId"] as? String) == wireThreadID else {
                                    return false
                                }
                                let itemNodeID = (itemParams["machine"] as? [String: Any])?["nodeId"] as? String
                                return itemNodeID == wireMachineNodeID
                            }
                            return true
                        })
                    if let subID = frame.subscriptionId, let meta {
                        desiredBySubID = desiredBySubID.filter { existingSubID, existingMeta in
                            existingSubID == subID
                                || !(existingMeta.environmentID == environmentID
                                    && existingMeta.scopeID == meta.scopeID
                                    && existingMeta.topic == meta.topic)
                        }
                        desiredBySubID[subID] = meta
                    }
                    let topic = !wireTopic.isEmpty ? wireTopic : (meta?.topic ?? "")
                    guard !topic.isEmpty else { continue }
                    let wireAfterCursor: String? = {
                        guard let afterVal = parsedRoot?["after"], !(afterVal is NSNull) else { return nil }
                        if let str = afterVal as? String, !str.isEmpty { return str }
                        if let dict = afterVal as? [String: Any] {
                            return LiveGoatCoreClientProjections.encodeJSON(dict)
                        }
                        return nil
                    }()
                    let effectiveCursor = meta != nil ? meta?.cursor : wireAfterCursor
                    let replayedParams = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(
                        topic: topic,
                        paramsJSON: meta?.baseParamsJSON ?? meta?.paramsJSON,
                        cursor: effectiveCursor
                    )
                    let effectivePayloadJSON = (effectiveCursor == wireAfterCursor) ? frame.payloadJson : nil
                    out.append(ReplayedHostSubscription(
                        subscriptionID: frame.subscriptionId,
                        scopeID: meta?.scopeID ?? "\(Self.initialHostScopePrefix)\(environmentID)",
                        environmentID: environmentID,
                        topic: topic,
                        paramsJSON: replayedParams,
                        cursor: effectiveCursor,
                        payloadJSON: effectivePayloadJSON
                    ))
                }
                return out
            } catch let ffiError as FfiRpcError {
                throw Self.mapFfiRpcError(ffiError)
            }
            #else
            _ = epoch
            return retained.map { item in
                let replayedParams = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(
                    topic: item.topic,
                    paramsJSON: item.baseParamsJSON ?? item.paramsJSON,
                    cursor: item.cursor
                )
                return ReplayedHostSubscription(
                    subscriptionID: "sub-\(nextSeqLocked())",
                    scopeID: item.scopeID,
                    environmentID: item.environmentID,
                    topic: item.topic,
                    paramsJSON: replayedParams,
                    cursor: item.cursor,
                    payloadJSON: nil
                )
            }
            #endif
        }
    }

    func lastCloseCodeForTesting(environmentID: String) -> UInt16? {
        lock.withLock { lastCloseCodeByEnv[environmentID] }
    }

    func onSocketClosed(environmentID: String, socketID: String, closeCode: UInt16?) {
        lock.withLock {
            let activeSocket = activeSocketByEnv[environmentID]
            let matchesActive = (activeSocket == socketID || (socketID.isEmpty && activeSocket != nil))
            guard matchesActive || activeSocket == nil else { return }
            if let closeCode {
                lastCloseCodeByEnv[environmentID] = closeCode
            } else {
                lastCloseCodeByEnv.removeValue(forKey: environmentID)
            }
            guard matchesActive else { return }
            let epoch = attachmentEpochByEnv[environmentID] ?? 0
            if closeCode == 4401 {
                revokedEnvs.insert(environmentID)
                desiredSubscriptionsByEnv.removeValue(forKey: environmentID)
                desiredBySubID = desiredBySubID.filter { $0.value.environmentID != environmentID }
            }
            activeSocketByEnv.removeValue(forKey: environmentID)
            clearPendingLocked(for: environmentID)
            #if canImport(GoatClientCore)
            if epoch > 0 {
                _ = try? ffiHandle.onSocketClosed(
                    environmentId: environmentID,
                    socketId: activeSocket ?? socketID,
                    attachmentEpoch: epoch,
                    closeCode: closeCode
                )
            }
            #else
            _ = epoch
            #endif
        }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            let previousSocket = activeSocketByEnv.removeValue(forKey: environmentID)
            lastCloseCodeByEnv.removeValue(forKey: environmentID)
            let epoch = attachmentEpochByEnv.removeValue(forKey: environmentID) ?? 0
            revokedEnvs.remove(environmentID)
            let scopes = Set((desiredSubscriptionsByEnv.removeValue(forKey: environmentID) ?? []).map(\.ffiScopeID))
            desiredBySubID = desiredBySubID.filter { $0.value.environmentID != environmentID }
            clearPendingLocked(for: environmentID)
            #if canImport(GoatClientCore)
            for scope in scopes {
                _ = try? ffiHandle.removeScope(scopeId: scope)
            }
            if let previousSocket, epoch > 0 {
                _ = try? ffiHandle.onSocketClosed(
                    environmentId: environmentID,
                    socketId: previousSocket,
                    attachmentEpoch: epoch,
                    closeCode: nil
                )
            }
            _ = try? ffiHandle.clearRevocation(environmentId: environmentID)
            #else
            _ = (previousSocket, epoch, scopes)
            #endif
        }
    }

    /// Canonical `RS-6` error mapping preserving structured `errorReason` / `errorCode` while
    /// preventing raw `FfiRpcError` / `FfiNativeClientError` debug strings from leaking to UI alerts.
    static func mapRpcError(
        errorCode: String?,
        errorReason: String?,
        message: String?
    ) -> any Error {
        let trimmedMessage = sanitizeRpcUserMessage(message)
        let candidateReason = [errorReason, errorCode]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty && Int($0) == nil }
        if let candidateReason {
            return LiveStructuredRPCError(reason: candidateReason, message: trimmedMessage)
        }
        return GoatCoreError.rpcFailure(message: trimmedMessage)
    }

    static func sanitizeRpcUserMessage(_ raw: String?) -> String {
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty else { return "Host RPC failed." }
        if trimmed.contains("FfiRpcError") || trimmed.contains("FfiNativeClientError") || trimmed.contains("SubsystemFailed") {
            let lower = trimmed.lowercased()
            if lower.contains("capacityexceeded") || lower.contains("outbound queue full") || lower.contains("backpressure") {
                return "Host connection is busy. Please try again in a moment."
            }
            if lower.contains("timeout") {
                return "Host request timed out. Please try again."
            }
            if lower.contains("revoked") || lower.contains("4401") {
                return "Session expired. Re-pair this machine to reconnect."
            }
            return "Host request could not be completed. Please try again."
        }
        return trimmed
    }

    #if canImport(GoatClientCore)
    static func mapFfiRpcError(_ error: FfiRpcError) -> any Error {
        switch error {
        case .Cancelled:
            return CancellationError()
        case .SocketNotAttached(let environmentId):
            return GoatCoreError.environmentOffline(environmentID: environmentId)
        case .Revoked:
            return GoatCoreError.rpcFailure(message: "Session expired. Re-pair this machine to reconnect.")
        case .Timeout(_, let timeoutMs):
            return GoatCoreError.rpcFailure(message: "Host request timed out after \(timeoutMs)ms.")
        case .CapacityExceeded(_, let limit):
            return GoatCoreError.rpcFailure(message: "Host is busy (limit \(limit) pending requests). Please retry in a moment.")
        case .PayloadTooLarge:
            return GoatCoreError.rpcFailure(message: "Request payload exceeds host frame size limit.")
        case .HostError(_, _, let reason):
            return mapRpcError(errorCode: nil, errorReason: nil, message: reason)
        case .InvalidRequest(let reason), .MalformedFrame(let reason), .Conflict(let reason), .Internal(let reason):
            return GoatCoreError.rpcFailure(message: sanitizeRpcUserMessage(reason))
        case .Poisoned:
            return GoatCoreError.rpcFailure(message: "Host connection reset. Reconnecting now.")
        }
    }
    #endif

    @discardableResult
    private func attachSocketLocked(environmentID: String, socketID: String) throws -> (attachmentEpoch: UInt64, previousSocketID: String?) {
        let previousSocket = activeSocketByEnv[environmentID]
        #if canImport(GoatClientCore)
        do {
            _ = try? ffiHandle.clearRevocation(environmentId: environmentID)
            let outcome = try ffiHandle.attachSocket(environmentId: environmentID, socketId: socketID)
            attachmentEpochByEnv[environmentID] = outcome.attachmentEpoch
            activeSocketByEnv[environmentID] = socketID
            if previousSocket != socketID {
                clearPendingLocked(for: environmentID)
            }
            return (outcome.attachmentEpoch, outcome.previousSocket?.socketId ?? previousSocket)
        } catch let ffiError as FfiRpcError {
            throw Self.mapFfiRpcError(ffiError)
        }
        #else
        let nextEpoch = (attachmentEpochByEnv[environmentID] ?? 0) &+ 1
        attachmentEpochByEnv[environmentID] = nextEpoch
        activeSocketByEnv[environmentID] = socketID
        if previousSocket != socketID {
            clearPendingLocked(for: environmentID)
        }
        return (nextEpoch, previousSocket)
        #endif
    }

    private func clearPendingLocked(for environmentID: String) {
        if let pending = pendingRequestIDsByEnv.removeValue(forKey: environmentID) {
            for reqID in pending {
                envByPendingRequestID.removeValue(forKey: reqID)
            }
        }
        quotaTokenByExternalRequestID = quotaTokenByExternalRequestID.filter { $0.value.environmentID != environmentID }
    }

    private func nextSeqLocked() -> UInt64 {
        nextSeq &+= 1
        return nextSeq
    }
}
