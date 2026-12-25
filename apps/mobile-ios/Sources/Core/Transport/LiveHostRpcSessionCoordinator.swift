import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Structured RPC refusal carrying the host's canonical `CommandError.reason` alongside its message.
struct LiveStructuredRPCError: Error, LocalizedError, Sendable {
    let reason: String
    let message: String
    var errorDescription: String? { GoatCoreErrorText.shown(message) }
}

// MARK: - RS-6 / R-19A HostRpcClientHandle Coordinator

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

/// A thread subscription that made room for a newer one; the host keeps sending it until it is told to stop.
struct EvictedSubscription: Equatable, Sendable {
    let scopeID: String
    let environmentID: String
    let topic: String
    /// The parameters exactly as they went over the wire, which name the feed on the handle that opened it.
    let sentParamsJSON: String?
}

/// Thread-safe Rust `HostRpcClientHandle` coordinator enforcing fair per-environment pending RPC
/// quotas (`maxPendingPerEnv: 128`), epoch-fenced socket attachment, reconnect subscription replay,
/// and redacted `FfiRpcError` / `FfiRoutedRpcError` mapping.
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
        scopeID.utf8.count <= 128 ? scopeID : UniFFINativeClientBridge.boundedSubscriptionScopeID(
            environmentID: environmentID, topic: topic, paramsJSON: scopeID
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
        let d = GoatClientCore.defaultRpcSessionConfig()
        let config = FfiRpcSessionConfig(
            wireProtocol: .hostWs, maxFrameBytes: d.maxFrameBytes, maxPendingRequests: d.maxPendingRequests,
            maxPendingPerEnv: self.maxPendingPerEnv, maxActiveSubscriptions: d.maxActiveSubscriptions,
            defaultTimeoutMs: d.defaultTimeoutMs, maxTimeoutMs: d.maxTimeoutMs
        )
        self.ffiHandle = (try? HostRpcClientHandle.withConfig(config: config)) ?? HostRpcClientHandle()
        #endif
    }

    private static func nowMs() -> UInt64 { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) }

    /// RN `threadMethod.ts`: `allowReplayGap` goes only with a thread subscribe that resumes from a cursor (`after`);
    /// a fresh open leaves the key out.
    static func offeringReplayGap(topic: String, paramsJSON: String?, cursor: String?) -> String? {
        guard topic == "subscribe_thread", let paramsJSON,
              var payload = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) else { return paramsJSON }
        let hasAfterCursor = cursor?.isEmpty == false || payload["after"].map { !($0 is NSNull) } == true
        #if canImport(GoatClientCore)
        let offers = GoatClientCore.shouldOfferAllowReplayGap(hasAfterCursor: hasAfterCursor)
        #else
        let offers = hasAfterCursor
        #endif
        guard offers else { return paramsJSON }
        payload["allowReplayGap"] = true
        return LiveGoatCoreClientProjections.encodeJSON(payload)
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
        environmentID: String, socketID: String, method: String,
        paramsJSON: String, clientRequestID: String? = nil, timeoutMs: UInt64? = nil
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
                    spec: FfiRpcRequestSpec(environmentId: environmentID, method: method, paramsJson: paramsJSON, timeoutMs: timeoutMs),
                    socketId: socketID, attachmentEpoch: epoch, clientRequestId: clientRequestID, nowMs: Self.nowMs()
                )
                let reqID = frame.requestId ?? "rpc-\(nextSeqLocked())"
                pendingRequestIDsByEnv[environmentID, default: []].insert(reqID)
                envByPendingRequestID[reqID] = environmentID
                return reqID
            } catch let ffiError as FfiRpcError { throw Self.mapFfiRpcError(ffiError) }
            #else
            _ = (method, paramsJSON, clientRequestID, timeoutMs, epoch)
            if (pendingRequestIDsByEnv[environmentID]?.count ?? 0) >= Int(maxPendingPerEnv) {
                throw GoatCoreError.rpcFailure(message: "Host is busy (limit \(maxPendingPerEnv) pending requests). Please retry in a moment.")
            }
            let reqID = "rpc-\(nextSeqLocked())"
            pendingRequestIDsByEnv[environmentID, default: []].insert(reqID)
            envByPendingRequestID[reqID] = environmentID
            return reqID
            #endif
        }
    }

    func bindExternalRequestID(_ externalRequestID: String, environmentID: String, quotaToken: String) {
        lock.withLock { quotaTokenByExternalRequestID[externalRequestID] = (environmentID, quotaToken) }
    }

    func completeExternalRequestID(_ externalRequestID: String) {
        if let bound = lock.withLock({ quotaTokenByExternalRequestID.removeValue(forKey: externalRequestID) }) {
            completePendingRequest(environmentID: bound.environmentID, requestID: bound.token)
        }
    }

    func completePendingRequest(environmentID: String? = nil, requestID: String) {
        lock.withLock {
            let env = environmentID ?? envByPendingRequestID[requestID]
            envByPendingRequestID.removeValue(forKey: requestID)
            if let env { pendingRequestIDsByEnv[env]?.remove(requestID) }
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
        scopeID: String, environmentID: String, socketID: String,
        topic: String, paramsJSON: String?, cursor: String? = nil,
        keepingScopes: Set<String> = [], onEvicted: (([EvictedSubscription]) -> Void)? = nil
    ) throws -> ReplayedHostSubscription {
        var evictions: [EvictedSubscription] = []
        // After the lock is released: the handler sends frames and takes the client's own lock.
        defer { if !evictions.isEmpty { onEvicted?(evictions) } }
        return try lock.withLock {
            if activeSocketByEnv[environmentID] != socketID {
                _ = try attachSocketLocked(environmentID: environmentID, socketID: socketID)
            }
            let effectiveParams = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(topic: topic, paramsJSON: paramsJSON, cursor: cursor)
            var list = desiredSubscriptionsByEnv.removeValue(forKey: environmentID) ?? []
            defer { desiredSubscriptionsByEnv[environmentID] = list }
            let stored: DesiredSubscription
            if let idx = list.firstIndex(where: { $0.scopeID == scopeID && $0.topic == topic && ($0.paramsJSON == effectiveParams || topic == "subscribe_cards") }) {
                let existing = list.remove(at: idx)
                let nextCursor = cursor ?? existing.cursor
                let nextBase = paramsJSON ?? existing.baseParamsJSON
                stored = DesiredSubscription(
                    scopeID: existing.scopeID, ffiScopeID: existing.ffiScopeID, environmentID: existing.environmentID,
                    topic: existing.topic, baseParamsJSON: nextBase,
                    paramsJSON: LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(topic: topic, paramsJSON: nextBase, cursor: nextCursor),
                    cursor: nextCursor
                )
                if scopeID.hasPrefix(Self.threadScopePrefix) {
                    // Opened anew. The Rust client keeps a limited number of records and does not replace the old one itself.
                    desiredBySubID = desiredBySubID.filter { $0.value.scopeID != existing.scopeID }
                    #if canImport(GoatClientCore)
                    _ = try? ffiHandle.removeScope(scopeId: existing.ffiScopeID)
                    #endif
                }
            } else {
                if scopeID.hasPrefix(Self.threadScopePrefix) {
                    var threadIndices = list.indices.filter { list[$0].scopeID.hasPrefix(Self.threadScopePrefix) }
                    while threadIndices.count >= Self.maxRetainedThreadSubscriptionsPerEnv,
                          let oldest = threadIndices.first(where: { !keepingScopes.contains(list[$0].scopeID) }) {
                        let evicted = list.remove(at: oldest)
                        evictions.append(EvictedSubscription(
                            scopeID: evicted.scopeID, environmentID: evicted.environmentID, topic: evicted.topic,
                            sentParamsJSON: Self.offeringReplayGap(topic: evicted.topic, paramsJSON: evicted.paramsJSON, cursor: evicted.cursor)
                        ))
                        desiredBySubID = desiredBySubID.filter { $0.value.scopeID != evicted.scopeID }
                        #if canImport(GoatClientCore)
                        _ = try? ffiHandle.removeScope(scopeId: evicted.ffiScopeID)
                        #endif
                        threadIndices = list.indices.filter { list[$0].scopeID.hasPrefix(Self.threadScopePrefix) }
                    }
                }
                stored = DesiredSubscription(
                    scopeID: scopeID, ffiScopeID: Self.resolvedFFIScopeID(scopeID: scopeID, environmentID: environmentID, topic: topic),
                    environmentID: environmentID, topic: topic, baseParamsJSON: paramsJSON, paramsJSON: effectiveParams, cursor: cursor
                )
            }
            list.append(stored)
            let epoch = attachmentEpochByEnv[environmentID] ?? 1
            #if canImport(GoatClientCore)
            do {
                let frame = try ffiHandle.subscribe(
                    scopeId: stored.ffiScopeID, socketId: socketID, attachmentEpoch: epoch,
                    topic: FfiStreamTopic(environmentId: environmentID, topic: topic, cursor: stored.cursor), paramsJson: stored.paramsJSON
                )
                if let subID = frame.subscriptionId { desiredBySubID[subID] = stored }
                return ReplayedHostSubscription(subscriptionID: frame.subscriptionId, scopeID: scopeID, environmentID: environmentID,
                                                topic: topic, paramsJSON: stored.paramsJSON, cursor: stored.cursor, payloadJSON: frame.payloadJson)
            } catch let ffiError as FfiRpcError { throw Self.mapFfiRpcError(ffiError) }
            #else
            let subID = "sub-\(nextSeqLocked())"
            desiredBySubID[subID] = stored
            _ = epoch
            return ReplayedHostSubscription(subscriptionID: subID, scopeID: scopeID, environmentID: environmentID,
                                            topic: topic, paramsJSON: stored.paramsJSON, cursor: stored.cursor, payloadJSON: nil)
            #endif
        }
    }

    /// The thread was opened again on its live subscription, so it is the last of the retained ones to go.
    func touchSubscription(environmentID: String, scopeID: String) {
        lock.withLock {
            guard var list = desiredSubscriptionsByEnv[environmentID], let index = list.firstIndex(where: { $0.scopeID == scopeID }),
                  index != list.count - 1 else { return }
            list.append(list.remove(at: index))
            desiredSubscriptionsByEnv[environmentID] = list
        }
    }

    func updateSubscriptionCursor(environmentID: String, topic: String, cursor: String?) {
        lock.withLock {
            guard var list = desiredSubscriptionsByEnv.removeValue(forKey: environmentID) else { return }
            defer { desiredSubscriptionsByEnv[environmentID] = list }
            for idx in list.indices where list[idx].topic == topic {
                let ex = list[idx]
                let updated = DesiredSubscription(
                    scopeID: ex.scopeID, ffiScopeID: ex.ffiScopeID, environmentID: ex.environmentID,
                    topic: ex.topic, baseParamsJSON: ex.baseParamsJSON,
                    paramsJSON: LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(topic: topic, paramsJSON: ex.baseParamsJSON ?? ex.paramsJSON, cursor: cursor),
                    cursor: cursor
                )
                list[idx] = updated
                for (subID, meta) in desiredBySubID where meta.scopeID == ex.scopeID && meta.topic == topic {
                    desiredBySubID[subID] = updated
                }
            }
        }
    }

    func replaySubscriptionsForEnvironment(environmentID: String, socketID: String) throws -> [ReplayedHostSubscription] {
        try lock.withLock {
            if activeSocketByEnv[environmentID] != socketID {
                _ = try attachSocketLocked(environmentID: environmentID, socketID: socketID)
            }
            let epoch = attachmentEpochByEnv[environmentID] ?? 1
            let retained = desiredSubscriptionsByEnv[environmentID] ?? []
            #if canImport(GoatClientCore)
            do {
                let frames = try ffiHandle.replaySubscriptionsForEnvironment(environmentId: environmentID, socketId: socketID, attachmentEpoch: epoch)
                return frames.compactMap { frame -> ReplayedHostSubscription? in
                    let parsed = LiveGoatCoreClientProjections.parseJSONObject(frame.payloadJson)
                    let wireTopic = (parsed?["type"] as? String) ?? ""
                    let wireTID = parsed?["threadId"] as? String
                    let wireNode = (parsed?["machine"] as? [String: Any])?["nodeId"] as? String
                    let meta = frame.subscriptionId.flatMap { desiredBySubID[$0] } ?? retained.first { item in
                        guard item.topic == wireTopic else { return false }
                        guard wireTopic == "subscribe_thread" else { return true }
                        guard let wireTID, let p = item.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
                              (p["threadId"] as? String) == wireTID else { return false }
                        return ((p["machine"] as? [String: Any])?["nodeId"] as? String) == wireNode
                    }
                    if let subID = frame.subscriptionId, let meta {
                        desiredBySubID = desiredBySubID.filter { $0.key == subID || !($0.value.environmentID == environmentID && $0.value.scopeID == meta.scopeID && $0.value.topic == meta.topic) }
                        desiredBySubID[subID] = meta
                    }
                    let topic = !wireTopic.isEmpty ? wireTopic : (meta?.topic ?? "")
                    guard !topic.isEmpty else { return nil }
                    let wireAfter: String? = {
                        guard let v = parsed?["after"], !(v is NSNull) else { return nil }
                        if let s = v as? String, !s.isEmpty { return s }
                        return (v as? [String: Any]).map(LiveGoatCoreClientProjections.encodeJSON)
                    }()
                    let cursor = meta != nil ? meta?.cursor : wireAfter
                    let params = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(topic: topic, paramsJSON: meta?.baseParamsJSON ?? meta?.paramsJSON, cursor: cursor)
                    return ReplayedHostSubscription(
                        subscriptionID: frame.subscriptionId, scopeID: meta?.scopeID ?? "\(Self.initialHostScopePrefix)\(environmentID)",
                        environmentID: environmentID, topic: topic, paramsJSON: params, cursor: cursor,
                        payloadJSON: (cursor == wireAfter) ? frame.payloadJson : nil
                    )
                }
            } catch let ffiError as FfiRpcError { throw Self.mapFfiRpcError(ffiError) }
            #else
            _ = epoch
            return retained.map { item in
                ReplayedHostSubscription(
                    subscriptionID: "sub-\(nextSeqLocked())", scopeID: item.scopeID, environmentID: item.environmentID,
                    topic: item.topic,
                    paramsJSON: LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(topic: item.topic, paramsJSON: item.baseParamsJSON ?? item.paramsJSON, cursor: item.cursor),
                    cursor: item.cursor, payloadJSON: nil
                )
            }
            #endif
        }
    }

    func lastCloseCodeForTesting(environmentID: String) -> UInt16? { lock.withLock { lastCloseCodeByEnv[environmentID] } }

    func onSocketClosed(environmentID: String, socketID: String, closeCode: UInt16?) {
        lock.withLock {
            let activeSocket = activeSocketByEnv[environmentID]
            let matchesActive = (activeSocket == socketID || (socketID.isEmpty && activeSocket != nil))
            guard matchesActive || activeSocket == nil else { return }
            lastCloseCodeByEnv[environmentID] = closeCode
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
                _ = try? ffiHandle.onSocketClosed(environmentId: environmentID, socketId: activeSocket ?? socketID, attachmentEpoch: epoch, closeCode: closeCode)
            }
            #else
            _ = epoch
            #endif
        }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            let prev = activeSocketByEnv.removeValue(forKey: environmentID)
            lastCloseCodeByEnv.removeValue(forKey: environmentID)
            let epoch = attachmentEpochByEnv.removeValue(forKey: environmentID) ?? 0
            revokedEnvs.remove(environmentID)
            let scopes = Set((desiredSubscriptionsByEnv.removeValue(forKey: environmentID) ?? []).map(\.ffiScopeID))
            desiredBySubID = desiredBySubID.filter { $0.value.environmentID != environmentID }
            clearPendingLocked(for: environmentID)
            #if canImport(GoatClientCore)
            for scope in scopes { _ = try? ffiHandle.removeScope(scopeId: scope) }
            if let prev, epoch > 0 { _ = try? ffiHandle.onSocketClosed(environmentId: environmentID, socketId: prev, attachmentEpoch: epoch, closeCode: nil) }
            _ = try? ffiHandle.clearRevocation(environmentId: environmentID)
            #else
            _ = (prev, epoch, scopes)
            #endif
        }
    }

    static func mapRpcError(errorCode: String?, errorReason: String?, message: String?) -> any Error {
        let trimmedMessage = sanitizeRpcUserMessage(message)
        let reason = [errorReason, errorCode].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty && Int($0) == nil }
        return reason.map { LiveStructuredRPCError(reason: $0, message: trimmedMessage) } ?? GoatCoreError.rpcFailure(message: trimmedMessage)
    }

    static func mapRoutedRpcError(_ error: MobileWireRoutedRpcError) -> any Error {
        switch error {
        case .remoteCapabilityBlocked(_, _, _, let reason, let detail):
            return LiveStructuredRPCError(reason: reason, message: detail)
        case .payloadTooLarge:
            return GoatCoreError.rpcFailure(message: "Request payload exceeds host frame size limit.")
        case .unparsedRemoteThreadID:
            return GoatCoreError.rpcFailure(message: "Invalid remote thread target.")
        case .conflatedPenNodeID, .invalidHostEnvironmentID, .conflictingMachineTarget:
            return GoatCoreError.rpcFailure(message: "Invalid target machine routing identifier.")
        case .localOnlyRemoteAttempt(let m), .remoteUnsupported(let m), .unknownRemoteMethod(let m):
            return GoatCoreError.rpcFailure(message: "Command '\(m)' is not supported on remote machines.")
        case .invalidIdentifier, .invalidParamsJSON, .reservedEnvelopeKey, .invalidMachineRef, .missingClientRequestID:
            return GoatCoreError.rpcFailure(message: "Host request could not be encoded. Please try again.")
        }
    }

    static func sanitizeRpcUserMessage(_ raw: String?) -> String {
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty else { return "Host RPC failed." }
        if trimmed.contains("FfiRpcError") || trimmed.contains("FfiNativeClientError") || trimmed.contains("SubsystemFailed") {
            let lower = trimmed.lowercased()
            if lower.contains("capacityexceeded") || lower.contains("outbound queue full") || lower.contains("backpressure") {
                return "Host connection is busy. Please try again in a moment."
            }
            if lower.contains("timeout") { return "Host request timed out. Please try again." }
            if lower.contains("revoked") || lower.contains("4401") { return "Session expired. Re-pair this machine to reconnect." }
            return "Host request could not be completed. Please try again."
        }
        return trimmed
    }

    #if canImport(GoatClientCore)
    static func mapFfiRpcError(_ error: FfiRpcError) -> any Error {
        switch error {
        case .Cancelled: return CancellationError()
        case .SocketNotAttached(let env): return GoatCoreError.environmentOffline(environmentID: env)
        case .Revoked: return GoatCoreError.rpcFailure(message: "Session expired. Re-pair this machine to reconnect.")
        case .Timeout(_, let ms): return GoatCoreError.rpcFailure(message: "Host request timed out after \(ms)ms.")
        case .CapacityExceeded(_, let limit): return GoatCoreError.rpcFailure(message: "Host is busy (limit \(limit) pending requests). Please retry in a moment.")
        case .PayloadTooLarge: return GoatCoreError.rpcFailure(message: "Request payload exceeds host frame size limit.")
        case .HostError(_, _, let reason): return mapRpcError(errorCode: nil, errorReason: nil, message: reason)
        case .InvalidRequest(let r), .MalformedFrame(let r), .Conflict(let r), .Internal(let r): return GoatCoreError.rpcFailure(message: sanitizeRpcUserMessage(r))
        case .Poisoned: return GoatCoreError.rpcFailure(message: "Host connection reset. Reconnecting now.")
        }
    }
    #endif

    @discardableResult
    private func attachSocketLocked(environmentID: String, socketID: String) throws -> (attachmentEpoch: UInt64, previousSocketID: String?) {
        let prev = activeSocketByEnv[environmentID]
        #if canImport(GoatClientCore)
        do {
            _ = try? ffiHandle.clearRevocation(environmentId: environmentID)
            let outcome = try ffiHandle.attachSocket(environmentId: environmentID, socketId: socketID)
            attachmentEpochByEnv[environmentID] = outcome.attachmentEpoch
            activeSocketByEnv[environmentID] = socketID
            if prev != socketID { clearPendingLocked(for: environmentID) }
            return (outcome.attachmentEpoch, outcome.previousSocket?.socketId ?? prev)
        } catch let ffiError as FfiRpcError { throw Self.mapFfiRpcError(ffiError) }
        #else
        let nextEpoch = (attachmentEpochByEnv[environmentID] ?? 0) &+ 1
        attachmentEpochByEnv[environmentID] = nextEpoch
        activeSocketByEnv[environmentID] = socketID
        if prev != socketID { clearPendingLocked(for: environmentID) }
        return (nextEpoch, prev)
        #endif
    }

    private func clearPendingLocked(for environmentID: String) {
        for reqID in pendingRequestIDsByEnv.removeValue(forKey: environmentID) ?? [] { envByPendingRequestID.removeValue(forKey: reqID) }
        quotaTokenByExternalRequestID = quotaTokenByExternalRequestID.filter { $0.value.environmentID != environmentID }
    }

    private func nextSeqLocked() -> UInt64 { nextSeq &+= 1; return nextSeq }
}
