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
        let environmentID: String
        let topic: String
        let paramsJSON: String?
        var cursor: String?
    }

    let maxPendingPerEnv: UInt32
    private let lock = NSLock()
    #if canImport(GoatClientCore)
    private let ffiHandle: HostRpcClientHandle
    #endif
    private var attachmentEpochByEnv: [String: UInt64] = [:]
    private var activeSocketByEnv: [String: String] = [:]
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
            let desired = DesiredSubscription(
                scopeID: scopeID,
                environmentID: environmentID,
                topic: topic,
                paramsJSON: paramsJSON,
                cursor: cursor
            )
            var list = desiredSubscriptionsByEnv[environmentID] ?? []
            if let idx = list.firstIndex(where: { $0.scopeID == scopeID && $0.topic == topic && $0.paramsJSON == paramsJSON }) {
                var existing = list.remove(at: idx)
                existing.cursor = cursor ?? existing.cursor
                list.append(existing)
            } else {
                if scopeID.hasPrefix(Self.threadScopePrefix) {
                    var threadIndices = list.indices.filter { list[$0].scopeID.hasPrefix(Self.threadScopePrefix) }
                    while threadIndices.count >= Self.maxRetainedThreadSubscriptionsPerEnv, let oldestIdx = threadIndices.first {
                        let evicted = list.remove(at: oldestIdx)
                        desiredBySubID = desiredBySubID.filter { $0.value.scopeID != evicted.scopeID }
                        #if canImport(GoatClientCore)
                        _ = try? ffiHandle.removeScope(scopeId: evicted.scopeID)
                        #endif
                        threadIndices = list.indices.filter { list[$0].scopeID.hasPrefix(Self.threadScopePrefix) }
                    }
                }
                list.append(desired)
            }
            desiredSubscriptionsByEnv[environmentID] = list

            let epoch = attachmentEpochByEnv[environmentID] ?? 1
            #if canImport(GoatClientCore)
            do {
                let frame = try ffiHandle.subscribe(
                    scopeId: scopeID,
                    socketId: socketID,
                    attachmentEpoch: epoch,
                    topic: FfiStreamTopic(environmentId: environmentID, topic: topic, cursor: cursor),
                    paramsJson: paramsJSON
                )
                if let subID = frame.subscriptionId {
                    desiredBySubID[subID] = desired
                }
                return ReplayedHostSubscription(
                    subscriptionID: frame.subscriptionId,
                    scopeID: scopeID,
                    environmentID: environmentID,
                    topic: topic,
                    paramsJSON: paramsJSON,
                    cursor: cursor,
                    payloadJSON: frame.payloadJson
                )
            } catch let ffiError as FfiRpcError {
                throw Self.mapFfiRpcError(ffiError)
            }
            #else
            let subID = "sub-\(nextSeqLocked())"
            desiredBySubID[subID] = desired
            _ = epoch
            return ReplayedHostSubscription(
                subscriptionID: subID,
                scopeID: scopeID,
                environmentID: environmentID,
                topic: topic,
                paramsJSON: paramsJSON,
                cursor: cursor,
                payloadJSON: nil
            )
            #endif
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
                        desiredBySubID[subID] = meta
                    }
                    let topic = !wireTopic.isEmpty ? wireTopic : (meta?.topic ?? "")
                    guard !topic.isEmpty else { continue }
                    out.append(ReplayedHostSubscription(
                        subscriptionID: frame.subscriptionId,
                        scopeID: meta?.scopeID ?? "\(Self.initialHostScopePrefix)\(environmentID)",
                        environmentID: environmentID,
                        topic: topic,
                        paramsJSON: meta?.paramsJSON,
                        cursor: meta?.cursor,
                        payloadJSON: frame.payloadJson
                    ))
                }
                return out
            } catch let ffiError as FfiRpcError {
                throw Self.mapFfiRpcError(ffiError)
            }
            #else
            _ = epoch
            return retained.map { item in
                ReplayedHostSubscription(
                    subscriptionID: "sub-\(nextSeqLocked())",
                    scopeID: item.scopeID,
                    environmentID: item.environmentID,
                    topic: item.topic,
                    paramsJSON: item.paramsJSON,
                    cursor: item.cursor,
                    payloadJSON: nil
                )
            }
            #endif
        }
    }

    func onSocketClosed(environmentID: String, socketID: String, closeCode: UInt16?) {
        lock.withLock {
            let activeSocket = activeSocketByEnv[environmentID]
            let matchesActive = (activeSocket == socketID || (socketID.isEmpty && activeSocket != nil))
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
            let epoch = attachmentEpochByEnv.removeValue(forKey: environmentID) ?? 0
            revokedEnvs.remove(environmentID)
            let scopes = Set((desiredSubscriptionsByEnv.removeValue(forKey: environmentID) ?? []).map(\.scopeID))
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
    static func mapFfiRpcErrorPayload(_ payload: FfiRpcErrorPayload) -> any Error {
        mapRpcError(
            errorCode: payload.errorCode,
            errorReason: payload.errorReason,
            message: payload.detailMessage
        )
    }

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

    private func attachSocketLocked(environmentID: String, socketID: String) throws -> UInt64 {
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
            return outcome.attachmentEpoch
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
        return nextEpoch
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

// MARK: - RS-9 Mobile Wire Routing Bridge (`mobile_wire_ffi`)

enum MobileWireRoutingError: Error, Equatable, Sendable {
    case invalidHostEnvironmentID
    case conflatedPenNodeID
    case invalidPenNodeID
    case invalidMachineName
    case invalidPoolOwner(reason: String)
    case poolOwnerNotReady(phase: String)
    case invalidRoutePath
    case noReachableTransport
    case routeNotProxyable
}

struct MobileWirePairedHost: Equatable, Sendable {
    let environmentID: String
    let penNodeID: String?
    let displayName: String?
}

struct MobileWirePoolOwnerView: Equatable, Sendable {
    let v: UInt32
    let clusterID: String
    let nodeID: String
    let generation: UInt64
    let rosterRevision: UInt64
    let phase: String
    let hubManaged: Bool
    let rosterBotIDs: [String]
}

struct MobileWireExpectedPoolOwner: Equatable, Sendable {
    let clusterID: String
    let nodeID: String
    let generation: UInt64
    let rosterRevision: UInt64
    let wireJSON: String
}

struct MobileWirePenHttpTarget: Equatable, Sendable {
    let transportEnvID: String
    let resolvedPath: String
    let machineQueryNodeID: String?
    let isRelayed: Bool
}

/// Thin Swift facade over Rust `LANE-RS-9` `mobile_wire_ffi` routing exports
/// (`wire_resolve_machine_ref`, `wire_resolve_expected_pool_owner`, `wire_resolve_pen_http_target`,
/// `wire_resolve_pen_relays`, and ID-space validators).
enum MobileWireRoutingBridge {
    static func isValidPenNodeID(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireIsValidPenNodeId(raw: raw)
        #else
        let bytes = raw.utf8
        guard bytes.count == 26 else { return false }
        return bytes.allSatisfy { ($0 >= 0x61 && $0 <= 0x7A) || ($0 >= 0x32 && $0 <= 0x37) }
        #endif
    }

    static func isValidHostEnvironmentID(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireIsValidHostEnvironmentId(raw: raw)
        #else
        let bytes = Array(raw.utf8)
        guard !bytes.isEmpty, bytes.count <= 256, !isValidPenNodeID(raw) else { return false }
        for (idx, b) in bytes.enumerated() {
            let isAlnum = (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A)
            let isSep = idx > 0 && (b == 0x2E || b == 0x5F || b == 0x2D)
            if !isAlnum && !isSep { return false }
        }
        return true
        #endif
    }

    static func resolveWireMachineRef(
        targetEnvID: String,
        pairedHosts: [MobileWirePairedHost]
    ) throws -> RemoteMachineWireTarget {
        #if canImport(GoatClientCore)
        do {
            let ffiHosts = pairedHosts.map {
                FfiWirePairedHost(environmentId: $0.environmentID, penNodeId: $0.penNodeID, displayName: $0.displayName)
            }
            let ref = try GoatClientCore.wireResolveMachineRef(targetEnvId: targetEnvID, pairedHosts: ffiHosts)
            return RemoteMachineWireTarget(nodeID: ref.nodeId, name: ref.name)
        } catch let err as FfiMobileWireError {
            throw mapWireError(err)
        }
        #else
        let trimmed = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(trimmed) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(trimmed) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let display = pairedHosts.first(where: { $0.environmentID.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed })?
            .displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = (display?.isEmpty == false) ? display! : trimmed
        return RemoteMachineWireTarget(nodeID: trimmed, name: name)
        #endif
    }

    static func resolveExpectedPoolOwner(
        targetEnvID: String,
        threadKind: String,
        botID: String? = nil,
        poolOwner: MobileWirePoolOwnerView?
    ) throws -> MobileWireExpectedPoolOwner? {
        #if canImport(GoatClientCore)
        do {
            let ffiOwner = poolOwner.map {
                FfiWirePoolOwnerView(
                    v: $0.v,
                    clusterId: $0.clusterID,
                    nodeId: $0.nodeID,
                    generation: $0.generation,
                    rosterRevision: $0.rosterRevision,
                    phase: $0.phase,
                    hubManaged: $0.hubManaged,
                    rosterBotIds: $0.rosterBotIDs
                )
            }
            guard let resolved = try GoatClientCore.wireResolveExpectedPoolOwner(
                targetEnvId: targetEnvID,
                threadKind: threadKind,
                botId: botID,
                poolOwner: ffiOwner
            ) else {
                return nil
            }
            return MobileWireExpectedPoolOwner(
                clusterID: resolved.clusterId,
                nodeID: resolved.nodeId,
                generation: resolved.generation,
                rosterRevision: resolved.rosterRevision,
                wireJSON: resolved.wireJson
            )
        } catch let err as FfiMobileWireError {
            throw mapWireError(err)
        }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        guard threadKind.trimmingCharacters(in: .whitespacesAndNewlines) == "bot",
              let owner = poolOwner, owner.hubManaged else {
            return nil
        }
        let ownerNode = owner.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(ownerNode) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(ownerNode) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let clusterID = owner.clusterID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidHostEnvironmentID(clusterID) else {
            throw MobileWireRoutingError.invalidPoolOwner(reason: "invalid clusterId")
        }
        guard owner.v == 1 else {
            throw MobileWireRoutingError.invalidPoolOwner(reason: "unsupported pool owner version \(owner.v)")
        }
        guard owner.generation > 0, owner.rosterRevision > 0 else {
            throw MobileWireRoutingError.invalidPoolOwner(reason: "generation and rosterRevision must be >= 1")
        }
        guard ownerNode == target else { return nil }
        let phase = owner.phase.trimmingCharacters(in: .whitespacesAndNewlines)
        guard phase == "ready" else { throw MobileWireRoutingError.poolOwnerNotReady(phase: phase) }
        if let botID = botID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !botID.isEmpty,
           !owner.rosterBotIDs.isEmpty,
           !owner.rosterBotIDs.contains(botID) {
            return nil
        }
        let wireJSON = LiveGoatCoreClientProjections.encodeJSON([
            "clusterId": clusterID,
            "nodeId": ownerNode,
            "generation": String(owner.generation),
            "rosterRevision": String(owner.rosterRevision),
        ])
        return MobileWireExpectedPoolOwner(
            clusterID: clusterID,
            nodeID: ownerNode,
            generation: owner.generation,
            rosterRevision: owner.rosterRevision,
            wireJSON: wireJSON
        )
        #endif
    }

    static func resolvePenHttpTarget(
        targetEnvID: String,
        routePath: String,
        pairedHosts: [MobileWirePairedHost],
        fleetHub: String?
    ) throws -> MobileWirePenHttpTarget {
        #if canImport(GoatClientCore)
        do {
            let ffiHosts = pairedHosts.map {
                FfiWirePairedHost(environmentId: $0.environmentID, penNodeId: $0.penNodeID, displayName: $0.displayName)
            }
            let target = try GoatClientCore.wireResolvePenHttpTarget(
                targetEnvId: targetEnvID,
                routePath: routePath,
                pairedHosts: ffiHosts,
                fleetHub: fleetHub
            )
            return MobileWirePenHttpTarget(
                transportEnvID: target.transportEnvId,
                resolvedPath: target.resolvedPath,
                machineQueryNodeID: target.machineQueryNodeId,
                isRelayed: target.isRelayed
            )
        } catch let err as FfiMobileWireError {
            throw mapWireError(err)
        }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        guard routePath.hasPrefix("/"),
              !routePath.contains("://"),
              !routePath.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            throw MobileWireRoutingError.invalidRoutePath
        }
        if pairedHosts.contains(where: { $0.environmentID.trimmingCharacters(in: .whitespacesAndNewlines) == target }) {
            return MobileWirePenHttpTarget(
                transportEnvID: target,
                resolvedPath: routePath,
                machineQueryNodeID: nil,
                isRelayed: false
            )
        }
        guard let rawHub = fleetHub?.trimmingCharacters(in: .whitespacesAndNewlines), !rawHub.isEmpty else {
            throw MobileWireRoutingError.noReachableTransport
        }
        if isValidPenNodeID(rawHub) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(rawHub) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        if rawHub == target {
            return MobileWirePenHttpTarget(
                transportEnvID: rawHub,
                resolvedPath: routePath,
                machineQueryNodeID: nil,
                isRelayed: false
            )
        }
        let pathOnly = String(routePath.split(separator: "?", maxSplits: 1).first ?? Substring(routePath))
        let segments = pathOnly.split(separator: "/").map(String.init)
        let proxyable = (segments.count == 4 && segments[0] == "api" && segments[1] == "bots" && segments[2] == "avatars")
            || (segments.count == 3 && segments[0] == "api" && segments[1] == "media-gen" && (segments[2] == "generate-image" || segments[2] == "library"))
            || (segments.count == 4 && segments[0] == "api" && segments[1] == "media-gen" && segments[2] == "file")
            || (segments.count >= 3 && segments[0] == "api" && segments[1] == "bots" && segments[2] == "connectors")
        guard proxyable else { throw MobileWireRoutingError.routeNotProxyable }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_.~"))
        let encoded = target.addingPercentEncoding(withAllowedCharacters: allowed) ?? target
        let parts = routePath.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        let beforeFrag = String(parts[0])
        let fragSuffix = parts.count > 1 ? "#\(parts[1])" : ""
        let resolved: String
        if let qIdx = beforeFrag.firstIndex(of: "?") {
            let base = String(beforeFrag[..<qIdx])
            let query = String(beforeFrag[beforeFrag.index(after: qIdx)...])
            let kept = query.split(separator: "&").filter { !$0.isEmpty && $0.split(separator: "=", maxSplits: 1).first != "machine" }.map(String.init)
            resolved = kept.isEmpty ? "\(base)?machine=\(encoded)" : "\(base)?\((kept + ["machine=\(encoded)"]).joined(separator: "&"))"
        } else {
            resolved = "\(beforeFrag)?machine=\(encoded)"
        }
        return MobileWirePenHttpTarget(
            transportEnvID: rawHub,
            resolvedPath: resolved + fragSuffix,
            machineQueryNodeID: target,
            isRelayed: true
        )
        #endif
    }

    static func resolvePenRelays(
        relays: [String],
        directEndpoints: [String],
        defaultRelays: [String]
    ) -> [String] {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireResolvePenRelays(
            relays: relays,
            directEndpoints: directEndpoints,
            defaultRelays: defaultRelays
        )
        #else
        let clean: ([String]) -> [String] = { items in
            items.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        }
        let explicit = clean(relays)
        if !explicit.isEmpty { return explicit }
        if directEndpoints.contains(where: { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
            return []
        }
        return clean(defaultRelays)
        #endif
    }

    #if canImport(GoatClientCore)
    private static func mapWireError(_ error: FfiMobileWireError) -> MobileWireRoutingError {
        switch error {
        case .InvalidHostEnvironmentId: return .invalidHostEnvironmentID
        case .ConflatedPenNodeId: return .conflatedPenNodeID
        case .InvalidPenNodeId: return .invalidPenNodeID
        case .InvalidMachineName: return .invalidMachineName
        case .InvalidPoolOwner(let reason): return .invalidPoolOwner(reason: reason)
        case .PoolOwnerNotReady(let phase): return .poolOwnerNotReady(phase: phase)
        case .InvalidRoutePath: return .invalidRoutePath
        case .NoReachableTransport: return .noReachableTransport
        case .RouteNotProxyable: return .routeNotProxyable
        default: return .invalidHostEnvironmentID
        }
    }
    #endif
}

/// Transport, RPC continuation lifecycle, zero-ping-pong wake/drain loop, and snapshot helpers
/// for `LiveGoatCoreClient`.
extension LiveGoatCoreClient {
    private static func unwrapStructuredRPCError(_ error: any Error, preserveStructuredReason: Bool) -> any Error {
        if let structured = error as? LiveStructuredRPCError, !preserveStructuredReason {
            return GoatCoreError.rpcFailure(message: structured.message)
        }
        return error
    }

    func pairedWireHostsSnapshot() -> [MobileWirePairedHost] {
        lock.withLock {
            machineOrder.compactMap { envID -> MobileWirePairedHost? in
                guard let rec = pairedMachines[envID] else { return nil }
                return MobileWirePairedHost(
                    environmentID: rec.environmentID,
                    penNodeID: rec.nodeID.isEmpty ? nil : rec.nodeID,
                    displayName: frames.hostLabel(for: envID) ?? rec.displayName
                )
            }
        }
    }

    func resolveWireMachineRef(targetEnvID: String) throws -> RemoteMachineWireTarget {
        try MobileWireRoutingBridge.resolveWireMachineRef(
            targetEnvID: targetEnvID,
            pairedHosts: pairedWireHostsSnapshot()
        )
    }

    func resolvePenHttpTarget(targetEnvID: String, routePath: String, fleetHub: String? = nil) throws -> MobileWirePenHttpTarget {
        try MobileWireRoutingBridge.resolvePenHttpTarget(
            targetEnvID: targetEnvID,
            routePath: routePath,
            pairedHosts: pairedWireHostsSnapshot(),
            fleetHub: fleetHub
        )
    }
    func performCanonicalRPCWithStructuredError(
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String? = nil,
        timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs,
        expectedSocketID: String? = nil
    ) async throws -> String? {
        try await performCanonicalRPCInternal(
            environmentID: environmentID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs,
            expectedSocketID: expectedSocketID,
            preserveStructuredReason: true
        )
    }

    func performCanonicalRPC(
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String? = nil,
        timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs,
        expectedSocketID: String? = nil
    ) async throws -> String? {
        try await performCanonicalRPCInternal(
            environmentID: environmentID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs,
            expectedSocketID: expectedSocketID,
            preserveStructuredReason: false
        )
    }

    /// Strict allowlist of pure read-only RPCs eligible for global single-flight deduplication
    /// (writes, mutations, token creators, and `refresh: true` requests are NEVER deduplicated).
    private static let singleFlightReadOnlyMethods: Set<String> = [
        "query_usage",
        "read_page",
        "get_turn_item",
        "search_threads",
        "workspace_list_entries",
        "workspace_read_file",
        "workspace_search_entries",
        "browse_directory",
        "list_refs",
        "git_status",
        "vcs_diff",
        "vcs_diff_file_contents",
        "vcs_patch",
        "terminal_list",
        "list_scheduled_tasks",
        "read_appearance",
        "computer_use_permissions",
        "pull_request_list",
        "pull_request_get",
        "pull_request_capabilities",
        "pull_request_timeline",
        "pull_request_diff",
        "pull_request_viewed_files",
        "pull_request_linked_threads",
        "pull_request_search",
        "pull_request_label_candidates",
        "pull_request_reviewer_candidates",
        "pull_request_check_log",
        "thread_pull_request",
        "forge_providers",
        "artifact_list",
        "artifact_get",
        "artifact_read_text",
        "memory_list_files",
        "memory_read_file",
        "memory_list_history_runs",
        "memory_effective_prompt",
        "memory_external_sources",
        "memory_search",
        "get_machine_new_thread_options",
    ]

    private static func normalizedSingleFlightKey(
        environmentID: String,
        socketID: String,
        method: String,
        paramsJSON: String
    ) -> ReadRPCFlightKey? {
        guard singleFlightReadOnlyMethods.contains(method) else { return nil }
        let trimmed = paramsJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.contains("\"refresh\":true") || trimmed.contains("\"refresh\": true") {
            return nil
        }
        let normalizedParams: String
        if trimmed.isEmpty || trimmed == "{}" {
            normalizedParams = "{}"
        } else if let obj = LiveGoatCoreClientProjections.parseJSONObject(trimmed) {
            if (obj["refresh"] as? Bool) == true { return nil }
            normalizedParams = LiveGoatCoreClientProjections.encodeJSON(obj)
        } else {
            normalizedParams = trimmed
        }
        return ReadRPCFlightKey(
            environmentID: environmentID,
            socketID: socketID,
            method: method,
            paramsJSON: normalizedParams
        )
    }

    private func performCanonicalRPCInternal(
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64,
        expectedSocketID: String?,
        preserveStructuredReason: Bool
    ) async throws -> String? {
        let socketID = try requireAttachedSocket(for: environmentID)
        if let expectedSocketID, socketID != expectedSocketID {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        if let flightKey = Self.normalizedSingleFlightKey(
            environmentID: environmentID,
            socketID: socketID,
            method: method,
            paramsJSON: paramsJSON
        ) {
            return try await performSingleFlightReadRPC(
                key: flightKey,
                paramsJSON: paramsJSON,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs,
                preserveStructuredReason: preserveStructuredReason
            )
        }

        let quotaToken = try frames.rpcSession.beginPendingRequest(
            environmentID: environmentID,
            socketID: socketID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs
        )
        defer { frames.rpcSession.completePendingRequest(environmentID: environmentID, requestID: quotaToken) }

        let requestID = try bridge.sendRpcRequest(
            socketID: socketID,
            environmentID: environmentID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs
        )

        let timeoutTask = Task { [weak self] in
            do {
                try await Task.sleep(nanoseconds: timeoutMs * 1_000_000)
            } catch {
                return
            }
            self?.bridge.cancelRpcRequest(requestID: requestID)
            self?.resolvePendingRPCOnly(
                requestID: requestID,
                result: .failure(GoatCoreError.rpcFailure(message: "RPC '\(method)' timed out after \(timeoutMs)ms."))
            )
        }
        defer { timeoutTask.cancel() }

        do {
            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    enum RegistrationAction {
                        case immediate(Result<String?, any Error>)
                        case registered
                    }
                    let action: RegistrationAction = lock.withLock {
                        if let early = earlyRPCResponses.removeValue(forKey: requestID) {
                            earlyRPCOrder.removeAll { $0 == requestID }
                            return .immediate(early)
                        }
                        if Task.isCancelled {
                            return .immediate(.failure(CancellationError()))
                        }
                        // Guard against disconnect racing between `sendRpcRequest` and registration.
                        guard socketIDByEnv[environmentID] == socketID else {
                            return .immediate(.failure(GoatCoreError.environmentOffline(environmentID: environmentID)))
                        }
                        pendingRPCs[requestID] = (environmentID: environmentID, continuation: continuation)
                        return .registered
                    }
                    if case .immediate(let result) = action {
                        continuation.resume(with: result)
                    }
                }
            } onCancel: { [weak self] in
                self?.bridge.cancelRpcRequest(requestID: requestID)
                self?.resolvePendingRPCOnly(requestID: requestID, result: .failure(CancellationError()))
            }
        } catch {
            throw Self.unwrapStructuredRPCError(error, preserveStructuredReason: preserveStructuredReason)
        }
    }

    /// Idempotently completes a `SharedReadRPCFlight` under `self.lock`, storing `completedResult`
    /// so any waiter still in `pendingRegistrations` observes the terminal outcome without losing it.
    private func finishSharedFlightLocked(
        _ flight: SharedReadRPCFlight,
        result: Result<String?, any Error>
    ) -> [CheckedContinuation<String?, any Error>] {
        guard flight.completedResult == nil else { return [] }
        flight.completedResult = result
        flight.isSending = false
        if inFlightReadRPCs[flight.key] === flight {
            inFlightReadRPCs.removeValue(forKey: flight.key)
        }
        if let reqID = flight.requestID, sharedFlightByRequestID[reqID] === flight {
            sharedFlightByRequestID.removeValue(forKey: reqID)
        }
        let waiters = Array(flight.waiters.values)
        flight.waiters.removeAll()
        return waiters
    }

    private func performSingleFlightReadRPC(
        key: ReadRPCFlightKey,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64,
        preserveStructuredReason: Bool
    ) async throws -> String? {
        let waiterID = UUID()
        let (flight, isLeader, sendTimeoutMs): (SharedReadRPCFlight, Bool, UInt64) = lock.withLock {
            if let existing = inFlightReadRPCs[key], existing.completedResult == nil {
                existing.maxTimeoutMs = max(existing.maxTimeoutMs, timeoutMs)
                existing.pendingRegistrations += 1
                return (existing, false, existing.maxTimeoutMs)
            }
            let created = SharedReadRPCFlight(key: key, timeoutMs: timeoutMs)
            created.pendingRegistrations = 1
            inFlightReadRPCs[key] = created
            return (created, true, created.maxTimeoutMs)
        }

        if isLeader {
            // Never call `bridge.sendRpcRequest` while holding `self.lock` (avoids lock-order inversion).
            var quotaToken: String?
            do {
                let token = try frames.rpcSession.beginPendingRequest(
                    environmentID: key.environmentID,
                    socketID: key.socketID,
                    method: key.method,
                    paramsJSON: paramsJSON,
                    clientRequestID: clientRequestID,
                    timeoutMs: sendTimeoutMs
                )
                quotaToken = token
                let requestID = try bridge.sendRpcRequest(
                    socketID: key.socketID,
                    environmentID: key.environmentID,
                    method: key.method,
                    paramsJSON: paramsJSON,
                    clientRequestID: clientRequestID,
                    timeoutMs: sendTimeoutMs
                )
                frames.rpcSession.bindExternalRequestID(requestID, environmentID: key.environmentID, quotaToken: token)
                quotaToken = nil
                enum LeaderOutcome {
                    case attached
                    case immediate(Result<String?, any Error>, [CheckedContinuation<String?, any Error>], cancelRequestID: String?)
                }
                let outcome: LeaderOutcome = lock.withLock {
                    flight.isSending = false
                    flight.requestID = requestID
                    if let alreadyDone = flight.completedResult {
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        return .immediate(alreadyDone, [], cancelRequestID: requestID)
                    }
                    if let early = earlyRPCResponses.removeValue(forKey: requestID) {
                        earlyRPCOrder.removeAll { $0 == requestID }
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        let waiters = finishSharedFlightLocked(flight, result: early)
                        return .immediate(early, waiters, cancelRequestID: nil)
                    }
                    guard socketIDByEnv[key.environmentID] == key.socketID else {
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        let err: Result<String?, any Error> = .failure(
                            GoatCoreError.environmentOffline(environmentID: key.environmentID)
                        )
                        let waiters = finishSharedFlightLocked(flight, result: err)
                        return .immediate(err, waiters, cancelRequestID: requestID)
                    }
                    sharedFlightByRequestID[requestID] = flight
                    return .attached
                }
                if case .immediate(let result, let joinedWaiters, let cancelReqID) = outcome {
                    frames.rpcSession.completeExternalRequestID(requestID)
                    if let cancelReqID {
                        bridge.cancelRpcRequest(requestID: cancelReqID)
                    }
                    for cont in joinedWaiters {
                        cont.resume(with: result)
                    }
                    switch result {
                    case .success(let value):
                        return value
                    case .failure(let err):
                        throw Self.unwrapStructuredRPCError(err, preserveStructuredReason: preserveStructuredReason)
                    }
                }
            } catch {
                if let quotaToken {
                    frames.rpcSession.completePendingRequest(environmentID: key.environmentID, requestID: quotaToken)
                }
                let joinedWaiters: [CheckedContinuation<String?, any Error>] = lock.withLock {
                    flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                    return finishSharedFlightLocked(flight, result: .failure(error))
                }
                for cont in joinedWaiters {
                    cont.resume(throwing: error)
                }
                throw Self.unwrapStructuredRPCError(error, preserveStructuredReason: preserveStructuredReason)
            }
        }

        let timeoutTask = Task { [weak self] in
            do {
                try await Task.sleep(nanoseconds: timeoutMs * 1_000_000)
            } catch {
                return
            }
            self?.cancelSingleFlightWaiter(
                flight: flight,
                waiterID: waiterID,
                error: GoatCoreError.rpcFailure(message: "RPC '\(key.method)' timed out after \(timeoutMs)ms.")
            )
        }
        defer { timeoutTask.cancel() }

        do {
            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    let (immediateResult, cancelRequestID): (Result<String?, any Error>?, String?) = lock.withLock {
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        if Task.isCancelled {
                            var reqToCancel: String?
                            if flight.completedResult == nil,
                               !flight.isSending,
                               flight.waiters.isEmpty,
                               flight.pendingRegistrations == 0 {
                                reqToCancel = flight.requestID
                                _ = finishSharedFlightLocked(flight, result: .failure(CancellationError()))
                            }
                            return (.failure(CancellationError()), reqToCancel)
                        }
                        if let done = flight.completedResult {
                            return (done, nil)
                        }
                        guard socketIDByEnv[key.environmentID] == key.socketID else {
                            let err = GoatCoreError.environmentOffline(environmentID: key.environmentID)
                            return (.failure(err), nil)
                        }
                        flight.waiters[waiterID] = continuation
                        return (nil, nil)
                    }
                    if let cancelRequestID {
                        frames.rpcSession.completeExternalRequestID(cancelRequestID)
                        bridge.cancelRpcRequest(requestID: cancelRequestID)
                    }
                    if let immediateResult {
                        continuation.resume(with: immediateResult)
                    }
                }
            } onCancel: { [weak self] in
                self?.cancelSingleFlightWaiter(flight: flight, waiterID: waiterID, error: CancellationError())
            }
        } catch {
            throw Self.unwrapStructuredRPCError(error, preserveStructuredReason: preserveStructuredReason)
        }
    }

    private func cancelSingleFlightWaiter(
        flight: SharedReadRPCFlight,
        waiterID: UUID,
        error: any Error
    ) {
        let (continuation, cancelRequestID): (CheckedContinuation<String?, any Error>?, String?) = lock.withLock {
            let cont = flight.waiters.removeValue(forKey: waiterID)
            var reqToCancel: String?
            if flight.completedResult == nil,
               !flight.isSending,
               flight.waiters.isEmpty,
               flight.pendingRegistrations == 0 {
                reqToCancel = flight.requestID
                _ = finishSharedFlightLocked(flight, result: .failure(error))
            }
            return (cont, reqToCancel)
        }
        if let cancelRequestID {
            frames.rpcSession.completeExternalRequestID(cancelRequestID)
            bridge.cancelRpcRequest(requestID: cancelRequestID)
        }
        continuation?.resume(throwing: error)
    }

    func sendFireAndForgetFrame(environmentID: String, frameJSON: String) throws {
        let socketID = try requireAttachedSocket(for: environmentID)
        try bridge.sendRawText(socketID: socketID, text: frameJSON)
    }

    func requireAttachedSocket(for environmentID: String) throws -> String {
        // Strict host isolation: NEVER fall back to another connected machine.
        guard let socketID = lock.withLock({ socketIDByEnv[environmentID] }) else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        return socketID
    }

    func connectMachineSocket(_ machine: PersistedPairedMachineRecord) throws {
        if MobileWireRoutingBridge.isValidHostEnvironmentID(machine.environmentID) {
            frames.catalog.recordLocalNodeID(machine.environmentID, forTransport: machine.environmentID)
        }
        frames.memory.clear(machine.environmentID)
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(
            for: machine,
            bridge: bridge,
            store: machineStore
        )
        let gen = lock.withLock { () -> UInt64 in
            let next = (socketGenerationByEnv[machine.environmentID] ?? 0) + 1
            socketGenerationByEnv[machine.environmentID] = next
            return next
        }
        let resolvedRelays = MobileWireRoutingBridge.resolvePenRelays(
            relays: machine.relays,
            directEndpoints: machine.direct,
            defaultRelays: bridge.compiledRelays()
        )
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: machine,
            generation: gen,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            compiledRelays: resolvedRelays
        )
        let replacedPendingSocket = lock.withLock { () -> String? in
            reconnectWorkItemByEnv.removeValue(forKey: machine.environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: machine.environmentID)
            let previousPending = pendingSocketIDByEnv[machine.environmentID]
            pendingSocketIDByEnv[machine.environmentID] = req.socketID
            connectionStatusByEnv[machine.environmentID] = .connecting
            subscribedThreadsByEnv.removeValue(forKey: machine.environmentID)
            return previousPending == req.socketID ? nil : previousPending
        }
        if let replacedPendingSocket {
            bridge.closeManagedSocket(socketID: replacedPendingSocket, reason: "superseded-pending")
        }
        do {
            try bridge.openManagedSocket(environmentID: machine.environmentID, request: req)
        } catch {
            let shouldRetry = lock.withLock { () -> Bool in
                if pendingSocketIDByEnv[machine.environmentID] == req.socketID {
                    pendingSocketIDByEnv.removeValue(forKey: machine.environmentID)
                }
                connectionStatusByEnv[machine.environmentID] = .offline
                return pairedMachines[machine.environmentID] != nil && !revokedEnvIDs.contains(machine.environmentID)
            }
            notifyWorkspaceChanged()
            if shouldRetry {
                scheduleReconnectBackoff(for: machine.environmentID)
            }
            throw error
        }
    }

    private static let initialHostSubscriptionTopics: [(topic: String, paramsJSON: String?)] = [
        ("subscribe_cards", LiveGoatCoreClientProjections.encodeJSON(["includeRemote": true])),
        ("subscribe_projects", nil),
        ("subscribe_providers", nil),
        ("subscribe_inbox", nil),
        ("subscribe_fleet", nil),
        ("subscribe_fleet_summary", nil),
        ("subscribe_host_status", nil),
        ("subscribe_settings", nil),
    ]

    /// Registers initial host topics (first connect) or replays all retained host + thread
    /// subscriptions via Rust `HostRpcClientHandle.replaySubscriptionsForEnvironment` (reconnect).
    func emitInitialHostSubscriptions(environmentID: String, socketID: String) {
        let toDispatch: [(topic: String, paramsJSON: String?, cursor: String?)]
        if frames.rpcSession.hasRetainedSubscriptions(for: environmentID),
           let replayed = try? frames.rpcSession.replaySubscriptionsForEnvironment(
               environmentID: environmentID,
               socketID: socketID
           ),
           !replayed.isEmpty {
            toDispatch = replayed.map { ($0.topic, $0.paramsJSON, $0.cursor) }
        } else {
            let scopeID = "\(LiveHostRpcSessionCoordinator.initialHostScopePrefix)\(environmentID)"
            toDispatch = Self.initialHostSubscriptionTopics.map { entry in
                _ = try? frames.rpcSession.registerSubscription(
                    scopeID: scopeID,
                    environmentID: environmentID,
                    socketID: socketID,
                    topic: entry.topic,
                    paramsJSON: entry.paramsJSON,
                    cursor: nil
                )
                return (entry.topic, entry.paramsJSON, nil)
            }
        }
        sendCurrentClientPresence(socketID: socketID)
        let failed = dispatchSubscriptionBatch(toDispatch, environmentID: environmentID, socketID: socketID)
        if !failed.isEmpty {
            let delays = lock.withLock { subscriptionRetryDelaysNs }
            Task.detached(priority: .utility) { [weak self] in
                guard let self else { return }
                var remaining = failed
                for delayNs in delays {
                    guard !remaining.isEmpty, self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else {
                        return
                    }
                    if delayNs > 0 { try? await Task.sleep(nanoseconds: delayNs) }
                    guard self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else { return }
                    remaining = self.dispatchSubscriptionBatch(remaining, environmentID: environmentID, socketID: socketID)
                }
            }
        }
    }

    private func dispatchSubscriptionBatch(
        _ entries: [(topic: String, paramsJSON: String?, cursor: String?)],
        environmentID: String,
        socketID: String
    ) -> [(topic: String, paramsJSON: String?, cursor: String?)] {
        var failed: [(topic: String, paramsJSON: String?, cursor: String?)] = []
        for entry in entries {
            do {
                try bridge.subscribeTopic(
                    socketID: socketID,
                    environmentID: environmentID,
                    topic: entry.topic,
                    paramsJSON: entry.paramsJSON,
                    cursor: entry.cursor
                )
                if entry.topic == "subscribe_thread",
                   let params = entry.paramsJSON,
                   let obj = LiveGoatCoreClientProjections.parseJSONObject(params),
                   let rawThreadID = obj["threadId"] as? String {
                    let remoteNode = (obj["machine"] as? [String: Any])?["nodeId"] as? String
                    let key = (remoteNode?.isEmpty == false) ? "\(remoteNode!)::\(rawThreadID)" : rawThreadID
                    lock.withLock { _ = subscribedThreadsByEnv[environmentID, default: []].insert(key) }
                }
            } catch {
                failed.append(entry)
            }
        }
        return failed
    }

    func invalidateOfflineShellSummaryLocked() {
        cachedOfflineShellSummary = nil
        offlineShellSummaryGeneration &+= 1
    }

    func notifyWorkspaceChanged() {
        let (shouldPostNow, cancelledBurst) = lock.withLock { () -> (Bool, DispatchWorkItem?) in
            let pendingBurst = workspaceBurstWorkItem
            workspaceBurstWorkItem = nil
            workspaceBurstGeneration &+= 1
            if drainBatchActive {
                drainPendingWorkspaceNotification = true
                return (false, pendingBurst)
            }
            perfWorkspaceNotificationCount &+= 1
            return (true, pendingBurst)
        }
        cancelledBurst?.cancel()
        if shouldPostNow {
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        }
    }

    /// Coalesces high-frequency `card_changed`/`cards_changed`/`card_removed` frames within a short
    /// burst window (default 60ms) so 20-host initial card streams trigger a handful of UI refreshes
    /// instead of hundreds/thousands of synchronous `NotificationCenter.post` storms.
    func notifyWorkspaceChangedCoalesced() {
        let workToSchedule: (item: DispatchWorkItem, delayNs: UInt64)? = lock.withLock {
            if drainBatchActive {
                drainPendingWorkspaceNotification = true
                return nil
            }
            if workspaceBurstWorkItem != nil {
                return nil
            }
            let delay = workspaceBurstCoalesceNanoseconds
            workspaceBurstGeneration &+= 1
            let token = workspaceBurstGeneration
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                let shouldPost = self.lock.withLock { () -> Bool in
                    guard self.workspaceBurstGeneration == token, self.workspaceBurstWorkItem != nil else {
                        return false
                    }
                    self.workspaceBurstWorkItem = nil
                    if self.drainBatchActive {
                        self.drainPendingWorkspaceNotification = true
                        return false
                    }
                    self.perfWorkspaceNotificationCount &+= 1
                    return true
                }
                if shouldPost {
                    NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
                }
            }
            workspaceBurstWorkItem = item
            return (item, delay)
        }
        if let work = workToSchedule {
            workspaceNotifyQueue.asyncAfter(
                deadline: .now() + .nanoseconds(Int(min(work.delayNs, UInt64(Int.max)))),
                execute: work.item
            )
        }
    }

    /// Returns true only when `rawThreadID` on `environmentID` is currently focused or actively
    /// subscribed so initial multi-host `card_changed` bursts never spam `.goatLiveThreadDidChange`
    /// for hundreds of unopened threads.
    func isThreadObservedForCardNotifications(environmentID: String, rawThreadID: String) -> Bool {
        let canonicalTargetEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: environmentID) ?? environmentID
        let matchesFocused = surfaceLock.withLock { () -> Bool in
            guard case .thread(let focusedEnv, let focusedRaw) = focusedThreadSurface else {
                return false
            }
            let canonicalFocusedEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: focusedEnv) ?? focusedEnv
            if focusedRaw == rawThreadID
                && (focusedEnv == environmentID || canonicalFocusedEnv == canonicalTargetEnv || focusedEnv.isEmpty) {
                return true
            }
            if let remote = Self.parseRemoteThreadPrefix(focusedRaw), remote.rawThreadID == rawThreadID {
                let canonicalRemote = frames.catalog.transportEnvironmentID(forLocalNodeID: remote.nodeID) ?? remote.nodeID
                if remote.nodeID == environmentID || canonicalRemote == canonicalTargetEnv {
                    return true
                }
            }
            return false
        }
        if matchesFocused { return true }
        let subscribedSnapshot: [String: Set<String>] = lock.withLock { subscribedThreadsByEnv }
        if let subs = subscribedSnapshot[environmentID], subs.contains(rawThreadID) {
            return true
        }
        if canonicalTargetEnv != environmentID,
           let subs = subscribedSnapshot[canonicalTargetEnv], subs.contains(rawThreadID) {
            return true
        }
        let directRemoteKey = "\(environmentID)::\(rawThreadID)"
        let canonicalRemoteKey = "\(canonicalTargetEnv)::\(rawThreadID)"
        for subs in subscribedSnapshot.values {
            if subs.contains(directRemoteKey) || subs.contains(canonicalRemoteKey) {
                return true
            }
            for entry in subs {
                guard let range = entry.range(of: "::"),
                      String(entry[range.upperBound...]) == rawThreadID else { continue }
                let subNode = String(entry[..<range.lowerBound])
                if (frames.catalog.transportEnvironmentID(forLocalNodeID: subNode) ?? subNode) == canonicalTargetEnv {
                    return true
                }
            }
        }
        return false
    }

    func notifyTerminalsChanged() {
        let shouldPostNow = lock.withLock { () -> Bool in
            if drainBatchActive {
                drainPendingTerminalsNotification = true
                return false
            }
            return true
        }
        if shouldPostNow {
            NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
        }
    }

    func invalidateOutboxEmptyCache(for environmentID: String?) {
        lock.withLock {
            if let environmentID, !environmentID.isEmpty {
                outboxEmptyConfirmedEnvs.remove(environmentID)
                outboxGenerationByEnv[environmentID] = (outboxGenerationByEnv[environmentID] ?? 0) &+ 1
            } else {
                outboxEmptyConfirmedEnvs.removeAll()
                let allKeys = Set(machineOrder).union(outboxGenerationByEnv.keys)
                for envID in allKeys {
                    outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
                }
            }
        }
    }

    /// Releases bounded volatile caches under memory pressure or user "Clear volatile cache".
    func trimVolatileCaches() {
        lock.withLock {
            cachedDiffRefsByKey.removeAll()
            cachedDiffFileMetaByKey.removeAll()
            cachedReviewCommentsList.removeAll()
            cachedUsageLedgerByEnv.removeAll()
            cachedPRListPagesByKey.removeAll()
            cachedPRStatsByKey.removeAll()
            uploadedAttachmentPreviewsByKey.removeAll()
            uploadedAttachmentPreviewOrder.removeAll()
            uploadedAttachmentPreviewTotalBytes = 0
            if cachedPullRequests.count > 64 {
                cachedPullRequests.removeAll()
            }
            if composerConfigByScopedThread.count > 64 {
                composerConfigByScopedThread.removeAll()
            }
            if maxSeqByScopedThread.count > 128 {
                maxSeqByScopedThread.removeAll()
            }
            if uploadedAttachmentsByKey.count > 64 {
                uploadedAttachmentsByKey.removeAll()
            }
            outboxEmptyConfirmedEnvs.removeAll()
            invalidateOfflineShellSummaryLocked()
            let allKeys = Set(machineOrder).union(outboxGenerationByEnv.keys)
            for envID in allKeys {
                outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            }
        }
        fileTreeCache.trimMemory()
        historyPages.clearAll()
        frames.clearParsedBotCaches()
    }

    func notifyThreadChanged(
        environmentID: String,
        rawThreadID: String,
        deltaItemID: String? = nil,
        deltaOffsetUTF16: UInt64? = nil,
        deltaText: String? = nil,
        deltaIsFinal: Bool? = nil,
        deltaRevision: UInt64? = nil
    ) {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        var userInfo: [AnyHashable: Any] = [
            "threadId": scoped,
            "rawThreadId": rawThreadID,
            "environmentId": environmentID,
        ]
        if let deltaItemID { userInfo["deltaItemId"] = deltaItemID }
        if let deltaOffsetUTF16 { userInfo["deltaOffsetUtf16"] = deltaOffsetUTF16 }
        if let deltaText { userInfo["deltaText"] = deltaText }
        if let deltaIsFinal { userInfo["deltaIsFinal"] = deltaIsFinal }
        if let deltaRevision { userInfo["deltaRevision"] = deltaRevision }
        NotificationCenter.default.post(
            name: .goatLiveThreadDidChange,
            object: nil,
            userInfo: userInfo
        )
    }

    /// Shared socket-promotion path for both `socketStateChanged("connected")` and `phone_hello`.
    /// Attaches the socket in Rust `HostRpcClientHandle`, replays retained subscriptions, and
    /// ensures any newly focused thread is subscribed.
    @discardableResult
    private func promoteConnectedSocket(environmentID: String, socketID: String) -> Bool {
        let resolvedSocket: String? = lock.withLock {
            let candidate = socketID.isEmpty ? (socketIDByEnv[environmentID] ?? pendingSocketIDByEnv[environmentID]) : socketID
            guard let candidate, !candidate.isEmpty else {
                connectionStatusByEnv[environmentID] = .online
                return nil
            }
            if pendingSocketIDByEnv[environmentID] == candidate {
                pendingSocketIDByEnv.removeValue(forKey: environmentID)
            }
            let previous = socketIDByEnv[environmentID]
            socketIDByEnv[environmentID] = candidate
            connectionStatusByEnv[environmentID] = .online
            invalidateOfflineShellSummaryLocked()
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
            guard previous != candidate else { return nil }
            subscribedThreadsByEnv.removeValue(forKey: environmentID)
            return candidate
        }
        guard let sock = resolvedSocket else { return false }
        _ = try? frames.rpcSession.attachSocket(environmentID: environmentID, socketID: sock)
        emitInitialHostSubscriptions(environmentID: environmentID, socketID: sock)
        resubscribeFocusedThreadIfNeeded(environmentID: environmentID)
        _ = enqueueBotHydration(envIDs: [environmentID], fromConnect: true)
        scheduleOutboxDrainOnReconnect(environmentID: environmentID, socketID: sock)
        return true
    }

    func handlePhoneHelloConnected(environmentID: String, socketID: String) {
        _ = promoteConnectedSocket(environmentID: environmentID, socketID: socketID)
    }

    func resubscribeFocusedThreadIfNeeded(environmentID: String) {
        let focused: (envID: String, rawThreadID: String)? = surfaceLock.withLock {
            guard case .thread(let envID, let rawThreadID) = focusedThreadSurface,
                  !rawThreadID.isEmpty else {
                return nil
            }
            return (envID, rawThreadID)
        }
        guard let focused else { return }
        if let target = try? resolveReadPageTarget(
            threadID: HostScopedThreadID.format(environmentID: focused.envID, threadID: focused.rawThreadID),
            machineID: focused.envID
        ) {
            // Fleet-relayed remote threads carry peer nodeId in `focused.envID` while their Pen socket
            // rides on `target.transportEnvironmentID` (the hub). Match on the transport environment!
            guard target.transportEnvironmentID == environmentID else { return }
            ensureThreadSubscribed(
                environmentID: target.transportEnvironmentID,
                rawThreadID: target.wireThreadID,
                remoteMachineWire: target.remoteMachineWire
            )
            let notifyEnv = (target.remoteMachineWire?["nodeId"] as? String)
                .flatMap { $0.isEmpty ? nil : $0 } ?? focused.envID
            notifyThreadChanged(environmentID: notifyEnv, rawThreadID: target.wireThreadID)
        } else {
            guard focused.envID == environmentID else { return }
            ensureThreadSubscribed(environmentID: focused.envID, rawThreadID: focused.rawThreadID)
            notifyThreadChanged(environmentID: focused.envID, rawThreadID: focused.rawThreadID)
        }
    }

    func ensureThreadSubscribed(
        environmentID: String,
        rawThreadID: String,
        remoteMachineWire: [String: Any]? = nil
    ) {
        let subscriptionKey: String = {
            if let nodeID = remoteMachineWire?["nodeId"] as? String, !nodeID.isEmpty {
                return "\(nodeID)::\(rawThreadID)"
            }
            return rawThreadID
        }()
        let socketID: String? = lock.withLock {
            guard let sock = socketIDByEnv[environmentID] else { return nil }
            var set = subscribedThreadsByEnv[environmentID] ?? []
            guard set.insert(subscriptionKey).inserted else { return nil }
            subscribedThreadsByEnv[environmentID] = set
            return sock
        }
        if let socketID {
            var payload: [String: Any] = ["threadId": rawThreadID]
            if let remoteMachineWire {
                payload["machine"] = remoteMachineWire
            }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            _ = try? frames.rpcSession.registerSubscription(
                scopeID: "\(LiveHostRpcSessionCoordinator.threadScopePrefix)\(environmentID)::\(subscriptionKey)",
                environmentID: environmentID,
                socketID: socketID,
                topic: "subscribe_thread",
                paramsJSON: params,
                cursor: nil
            )
            try? bridge.subscribeTopic(
                socketID: socketID,
                environmentID: environmentID,
                topic: "subscribe_thread",
                paramsJSON: params,
                cursor: nil
            )
        }
    }

    func scheduleDrain() {
        let shouldStart = lock.withLock { () -> Bool in
            drainPending = true
            guard !isDraining else { return false }
            isDraining = true
            return true
        }
        guard shouldStart else { return }
        drainQueue.async { [weak self] in
            self?.runDrainLoop()
        }
    }

    /// Waits for all queued reconnect and wake/drain work currently scheduled on `reconnectQueue` and
    /// `drainQueue` to finish (used by deterministic tests).
    func waitForDrainIdle() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            reconnectQueue.async {
                self.drainQueue.async {
                    continuation.resume()
                }
            }
        }
    }

    private func runDrainLoop() {
        while true {
            lock.withLock {
                drainPending = false
                drainBatchActive = true
                drainPendingWorkspaceNotification = false
                drainPendingTerminalsNotification = false
            }
            var remainingMore = false
            for _ in 0..<Self.maxDrainBatchesPerPass {
                let batch = bridge.drainChanges(maxItems: 64)
                for change in batch.changes {
                    handleChange(change)
                }
                remainingMore = batch.hasMore
                if !remainingMore { break }
            }
            let (shouldPostWorkspace, shouldPostTerminals, keepGoing, cancelledBurst) = lock.withLock { () -> (Bool, Bool, Bool, DispatchWorkItem?) in
                drainBatchActive = false
                let postWorkspace = drainPendingWorkspaceNotification
                let postTerminals = drainPendingTerminalsNotification
                drainPendingWorkspaceNotification = false
                drainPendingTerminalsNotification = false
                var pendingBurst: DispatchWorkItem?
                if postWorkspace {
                    pendingBurst = workspaceBurstWorkItem
                    workspaceBurstWorkItem = nil
                    workspaceBurstGeneration &+= 1
                    perfWorkspaceNotificationCount &+= 1
                }
                if remainingMore {
                    drainPending = true
                }
                if drainPending { return (postWorkspace, postTerminals, true, pendingBurst) }
                isDraining = false
                return (postWorkspace, postTerminals, false, pendingBurst)
            }
            cancelledBurst?.cancel()
            if shouldPostWorkspace {
                NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            }
            if shouldPostTerminals {
                NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
            }
            if !keepGoing { return }
        }
    }

    private func handleChange(_ change: NativeClientChange) {
        switch change {
        case .rpcResponseReceived(_, let requestID, let ok, let resultJSON, let errorCode, let errorMessage):
            if ok {
                deliverRPCResponse(requestID: requestID, result: .success(resultJSON))
            } else {
                deliverRPCResponse(
                    requestID: requestID,
                    result: .failure(
                        LiveHostRpcSessionCoordinator.mapRpcError(
                            errorCode: errorCode,
                            errorReason: nil,
                            message: errorMessage
                        )
                    )
                )
            }
        case .socketStateChanged(let envID, let socketID, let state, let detail):
            let lower = state.lowercased()
            if lower == "connected" || lower == "open" {
                promoteConnectedSocket(environmentID: envID, socketID: socketID)
                notifyWorkspaceChanged()
            } else {
                let isRevoked = (detail ?? "").contains("4401")
                let closeCode: UInt16? = isRevoked ? 4401 : detail.flatMap(UInt16.init)
                let (wasActive, wasPending, shouldRetry) = lock.withLock { () -> (Bool, Bool, Bool) in
                    let activeMatch = (socketIDByEnv[envID] == socketID || socketID.isEmpty)
                    let pendingMatch = (pendingSocketIDByEnv[envID] == socketID)
                    if pendingMatch {
                        pendingSocketIDByEnv.removeValue(forKey: envID)
                    }
                    if activeMatch {
                        socketIDByEnv.removeValue(forKey: envID)
                        subscribedThreadsByEnv.removeValue(forKey: envID)
                        lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                    }
                    guard activeMatch || pendingMatch else {
                        return (false, false, false)
                    }
                    connectionStatusByEnv[envID] = isRevoked ? .authExpired : .offline
                    invalidateOfflineShellSummaryLocked()
                    if isRevoked {
                        revokedEnvIDs.insert(envID)
                        reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                        reconnectTokenByEnv.removeValue(forKey: envID)
                        reconnectAttemptByEnv.removeValue(forKey: envID)
                        return (activeMatch, pendingMatch, false)
                    }
                    return (activeMatch, pendingMatch, pairedMachines[envID] != nil)
                }
                if wasActive || wasPending {
                    frames.rpcSession.onSocketClosed(environmentID: envID, socketID: socketID, closeCode: closeCode)
                }
                if wasActive {
                    lock.withLock {
                        _ = cachedUsageLedgerByEnv.removeValue(forKey: envID)
                    }
                    presenceAndPush.clearSocket(socketID)
                    frames.memory.clear(envID, socketID: socketID)
                    frames.livePreview.handleDisconnected(environmentID: envID)
                    frames.botSettings.cancelHostStatusWaiters(for: envID)
                    frames.catalog.clearPoolOwner(for: envID)
                    pruneStaleRemotePoolBots()
                    failPendingRPCs(for: envID, error: GoatCoreError.environmentOffline(environmentID: envID))
                }
                if wasActive || wasPending {
                    notifyWorkspaceChanged()
                    if shouldRetry {
                        scheduleReconnectBackoff(for: envID)
                    }
                }
            }
        case .threadDeltaAvailable(let envID, let threadID, let revision, let itemID, let offsetUTF16, let text, let isFinal):
            notifyThreadChanged(
                environmentID: envID,
                rawThreadID: threadID,
                deltaItemID: itemID,
                deltaOffsetUTF16: offsetUTF16,
                deltaText: text,
                deltaIsFinal: isFinal,
                deltaRevision: revision
            )
        case .outboxChanged(let envID, let clientRequestID):
            invalidateOutboxEmptyCache(for: envID.isEmpty ? nil : envID)
            if !clientRequestID.isEmpty {
                try? bridge.ackOutboxDelivered(clientRequestID: clientRequestID)
            }
        case .workspaceSnapshotChanged, .inboxSummaryUpdated:
            notifyWorkspaceChanged()
        case .hostFrameText, .unknown:
            break
        }
    }

    /// Delivers a real Rust drain response, caching into bounded `earlyRPCResponses` if it arrived pre-registration.
    func deliverRPCResponse(requestID: String, result: Result<String?, any Error>) {
        frames.rpcSession.completeExternalRequestID(requestID)
        let continuations: [CheckedContinuation<String?, any Error>] = lock.withLock {
            if let entry = pendingRPCs.removeValue(forKey: requestID) {
                return [entry.continuation]
            }
            if let flight = sharedFlightByRequestID[requestID] {
                return finishSharedFlightLocked(flight, result: result)
            }
            if earlyRPCResponses[requestID] == nil {
                earlyRPCOrder.append(requestID)
                if earlyRPCOrder.count > Self.maxEarlyResponses, let oldest = earlyRPCOrder.first {
                    earlyRPCOrder.removeFirst()
                    earlyRPCResponses.removeValue(forKey: oldest)
                }
            }
            earlyRPCResponses[requestID] = result
            return []
        }
        for continuation in continuations {
            continuation.resume(with: result)
        }
    }

    /// Resolves an in-flight pending RPC on timeout or cancellation ONLY (never pollutes `earlyRPCResponses`).
    func resolvePendingRPCOnly(requestID: String, result: Result<String?, any Error>) {
        let continuation: CheckedContinuation<String?, any Error>? = lock.withLock {
            pendingRPCs.removeValue(forKey: requestID)?.continuation
        }
        continuation?.resume(with: result)
    }

    func failPendingRPCs(for environmentID: String, error: any Error) {
        let toFail: [CheckedContinuation<String?, any Error>] = lock.withLock {
            var matched: [CheckedContinuation<String?, any Error>] = []
            for (reqID, entry) in pendingRPCs where entry.environmentID == environmentID {
                matched.append(entry.continuation)
                pendingRPCs.removeValue(forKey: reqID)
            }
            let matchingKeys = inFlightReadRPCs.keys.filter { $0.environmentID == environmentID }
            for key in matchingKeys {
                if let flight = inFlightReadRPCs[key] {
                    matched.append(contentsOf: finishSharedFlightLocked(flight, result: .failure(error)))
                }
            }
            return matched
        }
        for cont in toFail {
            cont.resume(throwing: error)
        }
    }

    func resolveEnvironmentID(explicit: String?) throws -> String {
        if let explicit, !explicit.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return explicit.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if let pairedActive = lock.withLock({ () -> String? in
            if let active = activeMachineID, pairedMachines[active] != nil {
                return active
            }
            return machineOrder.first
        }) {
            return pairedActive
        }
        throw GoatCoreError.environmentOffline(environmentID: "none")
    }

    func resolveEnvironmentAndThread(scopedOrRawThreadID: String?) throws -> (environmentID: String, threadID: String) {
        if let value = scopedOrRawThreadID, let parsed = HostScopedThreadID.parse(value) {
            return (parsed.environmentID, parsed.threadID)
        }
        let envID = try resolveEnvironmentID(explicit: nil)
        let raw = scopedOrRawThreadID.map(HostScopedThreadID.rawThreadID(from:)) ?? ""
        return (envID, raw)
    }

    func resolveDecisionTarget(decisionID: String) throws -> (environmentID: String, threadID: String) {
        if let meta = frames.inboxResolutionMeta(for: decisionID), !meta.threadID.isEmpty {
            return (meta.environmentID, meta.threadID)
        }
        if let target = frames.threadRequestTarget(for: decisionID) {
            return target
        }
        if let parsed = HostScopedThreadID.parse(decisionID) {
            return (parsed.environmentID, parsed.threadID)
        }
        if let items = try? bridge.listActivityItems(environmentID: nil),
           let match = items.first(where: { $0.id == decisionID || $0.threadID == decisionID }) {
            return (match.environmentID, match.threadID)
        }
        throw GoatCoreError.rpcFailure(message: "Unable to resolve host thread for inbox item '\(decisionID)'.")
    }

    func fetchThreadSummary(
        environmentID: String,
        rawThreadID: String,
        fallbackPinned: Bool?,
        fallbackArchived: Bool?
    ) async throws -> ThreadSummary {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        // Search deduped live threads across transports so relayed remote threads (stored under
        // hub transport envID rather than `remoteNodeID`) resolve their real card summary.
        if let live = frames.liveThreads().first(where: { $0.id == scoped }) {
            return live.copying(
                isPinned: fallbackPinned ?? live.isPinned,
                isArchived: fallbackArchived ?? live.isArchived
            )
        }
        let cards = (try? bridge.queryShellCards(environmentID: environmentID, limit: 200)) ?? []
        if let card = cards.first(where: { $0.threadID == rawThreadID }) {
            let base = LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            return ThreadSummary(
                id: base.id, title: base.title, projectName: base.projectName, machineName: base.machineName,
                previewText: base.previewText, runState: base.runState,
                unreadCount: base.unreadCount, isPinned: fallbackPinned ?? base.isPinned,
                isArchived: fallbackArchived ?? base.isArchived, isOwnedAgent: base.isOwnedAgent, machineID: base.machineID,
                status: base.status, projectID: base.projectID, projectTitle: base.projectTitle,
                projectWorkspaceRoot: base.projectWorkspaceRoot, updatedAt: base.updatedAt
            )
        }
        return ThreadSummary(
            id: scoped,
            title: rawThreadID, projectName: "", machineName: machineDisplayName(for: environmentID),
            previewText: "", runState: .idle, unreadCount: 0,
            isPinned: fallbackPinned ?? false, isArchived: fallbackArchived ?? false, isOwnedAgent: true, machineID: environmentID,
            status: .ready
        )
    }

    func buildWorkspaceSnapshot(
        shellCards: [NativeShellCardRecord]? = nil
    ) -> WorkspaceSnapshot {
        let hotShell = lock.withLock { cachedHotShellSnapshot }
        let liveThreads = frames.liveThreads()
        let caughtUpEnvs = frames.caughtUpCardEnvironments()
        let threads: [ThreadSummary]
        if !liveThreads.isEmpty {
            // Merge cached hot-shell cards per machine so when Host 1 connects first (1/21),
            // cached cards for Hosts 2..21 stay populated on screen AND in `hot-shell-v1.json`
            // until each host delivers its own live cards or `cards_caught_up`.
            let authoritativeEnvs = Set(liveThreads.map(\.machineID)).union(caughtUpEnvs)
            let liveIDs = Set(liveThreads.map(\.id))
            let cachedRemainder = hydratedHotShellThreads(from: hotShell, machineIDFilter: nil).filter {
                !authoritativeEnvs.contains($0.machineID) && !liveIDs.contains($0.id)
            }
            threads = liveThreads + cachedRemainder
        } else {
            let fallbackCards: [NativeShellCardRecord]
            if let provided = shellCards {
                fallbackCards = provided
            } else {
                lock.withLock { perfShellCardsQueryCount &+= 1 }
                fallbackCards = (try? bridge.queryShellCards(environmentID: nil, limit: 200)) ?? []
            }
            let sqliteThreads = fallbackCards.map { card in
                LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            }
            let authoritativeEnvs = Set(sqliteThreads.map(\.machineID)).union(caughtUpEnvs)
            let sqliteIDs = Set(sqliteThreads.map(\.id))
            let cachedRemainder = hydratedHotShellThreads(from: hotShell, machineIDFilter: nil).filter {
                !authoritativeEnvs.contains($0.machineID) && !sqliteIDs.contains($0.id)
            }
            threads = sqliteThreads + cachedRemainder
        }
        // #6664: Inbox is fed strictly by authoritative live `HostFrame::Inbox` frames
        // (zero activity-feed fallback, so running/unread-done/snoozed activities never leak
        // into the Inbox tab or turn the online machine pill dot orange).
        let inbox: [InboxDecisionItem] = frames.liveInboxItems()
        let threadCountByMachine: [String: Int] = threads.reduce(into: [:]) { counts, thread in
            counts[thread.machineID, default: 0] += 1
        }
        let (pairedRecords, connectedEnvs, activeID, envOrder, rawBotsByEnv, remotePoolBots, anyPairedOffline) = lock.withLock {
            () -> ([(record: PersistedPairedMachineRecord, status: MachineConnectionStatus, isLive: Bool)], Set<String>, String?, [String], [String: String], [(hubNodeID: String, rawJSON: String)], Bool) in
            var connected = Set<String>()
            var records: [(PersistedPairedMachineRecord, MachineConnectionStatus, Bool)] = []
            records.reserveCapacity(machineOrder.count)
            var offlineFound = false
            for envID in machineOrder {
                guard let rec = pairedMachines[envID] else { continue }
                let status = connectionStatusByEnv[envID] ?? .offline
                let isLiveMachine = (status == .online && socketIDByEnv[envID] != nil)
                if isLiveMachine {
                    connected.insert(envID)
                } else {
                    offlineFound = true
                }
                records.append((rec, status, isLiveMachine))
            }
            let activeRemoteHubIDs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard connected.contains(envID),
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            let remoteBots = cachedRemotePoolBotsByHub
                .filter { activeRemoteHubIDs.contains($0.key) }
                .sorted { $0.key < $1.key }
                .map { (hubNodeID: $0.key, rawJSON: $0.value.rawJSON) }
            return (records, connected, activeMachineID, machineOrder, cachedBotsRawJSONByEnv, remoteBots, offlineFound)
        }
        let rawFleetPeers = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs)
        let anyFleetOffline = rawFleetPeers.contains { peer in
            guard !peer.isHidden else { return false }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            return !(transportOnline && peer.isEnabled && peer.isOnline)
        }
        // R7-06: cached per-machine waiting/running counts from Rust `shell_summary` apply strictly
        // to non-live machines (`useFleetMachines.ts:317-366`), so skip the FFI query when all machines
        // are online and cache with a 5s TTL (invalidated on socket state changes) so a single offline
        // host in a 20/21 fleet never triggers 22x SQLite reads on every workspace refresh.
        let cachedCountsByMachine: [String: NativeShellMachineCountRecord]
        if anyPairedOffline || anyFleetOffline {
            let now = Date()
            let (cached, startGen) = lock.withLock { (cachedOfflineShellSummary, offlineShellSummaryGeneration) }
            if let cached,
               now.timeIntervalSince(cached.fetchedAt) < Self.offlineShellSummaryTTLSeconds {
                cachedCountsByMachine = cached.byMachine
            } else {
                lock.withLock { perfShellSummaryQueryCount &+= 1 }
                let fetched = Dictionary(
                    (bridge.shellSummary()?.machines ?? []).map { ($0.machineID, $0) },
                    uniquingKeysWith: { first, _ in first }
                )
                lock.withLock {
                    if offlineShellSummaryGeneration == startGen {
                        cachedOfflineShellSummary = (fetchedAt: now, byMachine: fetched)
                    }
                }
                cachedCountsByMachine = fetched
            }
        } else {
            cachedCountsByMachine = [:]
        }
        let hotShellMachinesByID: [String: NativeHotShellMachineSummary] = Dictionary(
            (hotShell?.machines ?? []).map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        var seenFleetNodeIDs = Set<String>()
        var pairedMachinesList: [MachineSummary] = []
        pairedMachinesList.reserveCapacity(pairedRecords.count)
        for entry in pairedRecords {
            let rec = entry.record
            seenFleetNodeIDs.insert(rec.environmentID)
            seenFleetNodeIDs.insert(rec.nodeID)
            let count = threadCountByMachine[rec.environmentID] ?? 0
            let cached = entry.isLive ? nil : (cachedCountsByMachine[rec.environmentID] ?? cachedCountsByMachine[rec.nodeID])
            let hotMachine = entry.isLive ? nil : (hotShellMachinesByID[rec.environmentID] ?? hotShellMachinesByID[rec.nodeID])
            let waitingCount = cached.map { Int($0.needsYouCards) } ?? hotMachine?.waiting
            let runningCount = cached.map { Int($0.runningCards) } ?? hotMachine?.running
            pairedMachinesList.append(
                rec.toMachineSummary(
                    status: entry.status,
                    activeThreadCount: count,
                    waitingCount: waitingCount,
                    runningCount: runningCount
                )
            )
        }
        var fleetMachines: [MachineSummary] = rawFleetPeers.compactMap { peer -> MachineSummary? in
            guard !peer.isHidden, seenFleetNodeIDs.insert(peer.nodeID).inserted else { return nil }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            let peerStatus: MachineConnectionStatus = (transportOnline && peer.isEnabled && peer.isOnline) ? .online : .offline
            let threadCount = threadCountByMachine[peer.nodeID] ?? 0
            let cached = (peerStatus == .online) ? nil : cachedCountsByMachine[peer.nodeID]
            let hotMachine = (peerStatus == .online) ? nil : hotShellMachinesByID[peer.nodeID]
            let hubName = machineDisplayName(for: peer.transportEnvironmentID)
            let address = peer.hostAddress.isEmpty ? (peer.isHub ? "Hub" : "via \(hubName)") : peer.hostAddress
            return MachineSummary(
                id: peer.nodeID,
                name: peer.label,
                transportLabel: peer.routeKind.rawValue,
                status: peerStatus,
                activeThreadCount: max(threadCount, peer.activeThreadCount ?? 0),
                routeKind: peer.routeKind,
                hostAddress: address,
                waitingCount: peer.waitingCount ?? cached.map { Int($0.needsYouCards) } ?? hotMachine?.waiting,
                runningCount: peer.runningCount ?? cached.map { Int($0.runningCards) } ?? hotMachine?.running
            )
        }
        // Cold-start fleet hydration: before `subscribe_fleet` arrives from 0/21 connecting sockets,
        // hydrate cached fleet peers from the persisted hot-shell snapshot (up to 30 total machines).
        if rawFleetPeers.isEmpty, let cachedMachines = hotShell?.machines, !cachedMachines.isEmpty {
            let maxMachines = NativeHotShellSnapshot.maxMachines
            for cached in cachedMachines where (pairedMachinesList.count + fleetMachines.count) < maxMachines {
                guard seenFleetNodeIDs.insert(cached.id).inserted else { continue }
                let routeKind = ConnectionRouteKind(rawValue: cached.routeKind) ?? .penRelay
                fleetMachines.append(MachineSummary(
                    id: cached.id,
                    name: cached.name,
                    transportLabel: cached.routeKind,
                    status: connectedEnvs.isEmpty ? .connecting : .offline,
                    activeThreadCount: threadCountByMachine[cached.id] ?? 0,
                    routeKind: routeKind,
                    hostAddress: cached.hostAddress ?? "",
                    waitingCount: cached.waiting,
                    runningCount: cached.running
                ))
            }
        }
        let machines = pairedMachinesList + fleetMachines
        let activeMachine = activeID.flatMap { id in machines.first(where: { $0.id == id }) } ?? machines.first
        var bots = projectWorkspaceBots(
            envOrder: envOrder,
            rawBotsByEnv: rawBotsByEnv,
            remotePoolBots: remotePoolBots,
            inbox: inbox
        )
        // Cold-start bot hydration: for environments whose live bot frames / RPCs haven't arrived yet,
        // hydrate cached bot roster summaries from `NativeHotShellSnapshot` so BotsTab never blanks
        // while 0/21 sockets are still connecting. Once a connected host returns an authoritative
        // `bots_snapshot` OR `list_bots` response (even if empty `{"bots":[]}`), never resurrect cached bots.
        let hydratedCachedBots = mergeCachedHotShellBots(
            into: bots,
            cachedBots: hotShell?.bots,
            validMachineIDs: Set(machines.map(\.id)),
            connectedEnvs: connectedEnvs,
            rawBotsByEnv: rawBotsByEnv
        )
        bots.append(contentsOf: hydratedCachedBots.map { $0.toBotRosterItem() })
        let anyOnlineBotsPending: Bool = {
            guard !connectedEnvs.isEmpty else { return false }
            if lock.withLock({ remotePoolBotsRefreshInFlight }) { return true }
            for envID in connectedEnvs {
                let botSnap = frames.botSettings.snapshot(for: envID)
                if !botSnap.botsSnapshotReady && rawBotsByEnv[envID] == nil {
                    return true
                }
            }
            return false
        }()
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: activeMachine, machines: machines, bots: bots,
            threads: threads, inboxItems: inbox,
            librarySections: LiveGoatCoreClientProjections.defaultLibrarySections(threadCount: threads.count, machineCount: machines.count),
            isBotsSyncing: bots.isEmpty && anyOnlineBotsPending
        )
        // Persist compacted hot-shell snapshot (<=256 KiB / <=30 machines / <=50 cards + bots)
        // whenever live connected data is present (never overwrite good cache with empty cold-start data).
        if !connectedEnvs.isEmpty && (!liveThreads.isEmpty || !bots.isEmpty) {
            scheduleHotShellPersist(from: snapshot, connectedEnvs: connectedEnvs, rawBotsByEnv: rawBotsByEnv)
        }
        return snapshot
    }

    /// Returns an immediate synchronous cached workspace snapshot hydrated from disk hot-shell cache
    /// (plus paired machine records) for Frame 0 cold-launch rendering before 0/21 sockets finish dialing.
    func cachedHotShellWorkspaceSnapshot() -> WorkspaceSnapshot? {
        let (hasPaired, hotShell) = lock.withLock { (!machineOrder.isEmpty, cachedHotShellSnapshot) }
        guard hasPaired, let hotShell, (!hotShell.cards.isEmpty || !hotShell.bots.isEmpty) else {
            return nil
        }
        return buildWorkspaceSnapshot(shellCards: [])
    }

    func hydratedHotShellThreads(machineIDFilter: String?) -> [ThreadSummary] {
        let hotShell = lock.withLock { cachedHotShellSnapshot }
        return hydratedHotShellThreads(from: hotShell, machineIDFilter: machineIDFilter)
    }

    private func hydratedHotShellThreads(
        from hotShell: NativeHotShellSnapshot?,
        machineIDFilter: String?
    ) -> [ThreadSummary] {
        guard let cards = hotShell?.cards, !cards.isEmpty else { return [] }
        let knownMachines: Set<String> = lock.withLock {
            var ids = Set(pairedMachines.keys)
            for m in hotShell?.machines ?? [] { ids.insert(m.id) }
            return ids
        }
        return cards.compactMap { card -> ThreadSummary? in
            guard knownMachines.contains(card.environmentID) else { return nil }
            if let filter = machineIDFilter, !filter.isEmpty, card.environmentID != filter {
                return nil
            }
            let machineName = card.machineName ?? machineDisplayName(for: card.environmentID)
            return card.toThreadSummary(machineName: machineName)
        }
    }

    private func mergeCachedHotShellBots(
        into liveBots: [BotRosterItem],
        cachedBots: [NativeHotShellBotSummary]?,
        validMachineIDs: Set<String>,
        connectedEnvs: Set<String>,
        rawBotsByEnv: [String: String]
    ) -> [NativeHotShellBotSummary] {
        guard let cachedBots, !cachedBots.isEmpty else { return [] }
        let coveredMachines = Set(liveBots.map(\.machineID))
        var seenBotIDs = Set(liveBots.map(\.id))
        var retained: [NativeHotShellBotSummary] = []
        for cached in cachedBots {
            let envID = cached.environmentID
            guard validMachineIDs.contains(envID),
                  !coveredMachines.contains(envID),
                  seenBotIDs.insert(cached.id).inserted else { continue }
            if connectedEnvs.contains(envID) {
                let botSnap = frames.botSettings.snapshot(for: envID)
                if botSnap.botsSnapshotReady || rawBotsByEnv[envID] != nil { continue }
            }
            retained.append(cached)
        }
        return retained
    }

    private func scheduleHotShellPersist(
        from snapshot: WorkspaceSnapshot,
        connectedEnvs: Set<String> = [],
        rawBotsByEnv: [String: String] = [:]
    ) {
        var candidate = NativeHotShellSnapshot.build(from: snapshot)
        let shouldWrite: Bool = lock.withLock {
            // Preserve previously cached bots for connected hosts that are still streaming cards before
            // `bot_changed` / `cards_caught_up` arrive (`cards_answer.rs:202`) so early `card_changed`
            // bursts never wipe persisted hot-shell bots to `[]`.
            let preserved = mergeCachedHotShellBots(
                into: snapshot.bots,
                cachedBots: cachedHotShellSnapshot?.bots,
                validMachineIDs: Set(snapshot.machines.map(\.id)),
                connectedEnvs: connectedEnvs,
                rawBotsByEnv: rawBotsByEnv
            )
            if !preserved.isEmpty {
                candidate = NativeHotShellSnapshot(
                    schemaVersion: candidate.schemaVersion,
                    savedAtMs: candidate.savedAtMs,
                    activeMachineID: candidate.activeMachineID,
                    machines: candidate.machines,
                    cards: candidate.cards,
                    bots: candidate.bots + preserved,
                    inboxCounts: candidate.inboxCounts
                )
            }
            let signature = "\(candidate.activeMachineID ?? "")|\(candidate.machines.count)|\(candidate.cards.count)|\(candidate.cards.first?.threadID ?? "")|\(candidate.cards.first?.updatedAtMs ?? 0)|\(candidate.bots.count)|\(candidate.inboxCounts.needsYou)"
            cachedHotShellSnapshot = candidate
            guard signature != hotShellLastPersistKey else { return false }
            hotShellLastPersistKey = signature
            return true
        }
        guard shouldWrite else { return }
        hotShellStore.writeAsync(candidate)
    }

    private func projectWorkspaceBots(
        envOrder: [String],
        rawBotsByEnv: [String: String],
        remotePoolBots: [(hubNodeID: String, rawJSON: String)],
        inbox: [InboxDecisionItem]
    ) -> [BotRosterItem] {
        // Single-pass O(N) cached lookup maps instead of O(M×N) per-machine thread scans & JSON re-parsing.
        let threadIndex = frames.liveThreadsIndexForBots()
        let nodeIDByEnv: [String: String] = lock.withLock {
            var map: [String: String] = [:]
            for envID in envOrder {
                if let nodeID = pairedMachines[envID]?.nodeID {
                    map[envID] = nodeID
                }
            }
            return map
        }
        var result: [BotRosterItem] = []
        var seenKeys = Set<String>()
        var coveredEnvs = Set<String>()
        var mainBotKeys = Set<String>()
        for envID in envOrder {
            let botSnap = frames.botSettings.snapshot(for: envID)
            let parsedProfiles: [ParsedBotProfile]
            if !botSnap.botsByID.isEmpty {
                parsedProfiles = frames.parsedBotProfiles(environmentID: envID, botsByID: botSnap.botsByID)
            } else if !botSnap.botsSnapshotReady, let rawJSON = rawBotsByEnv[envID] {
                parsedProfiles = frames.parsedBotBundle(bundleKey: "env:\(envID)", rawJSON: rawJSON)
            } else {
                parsedProfiles = []
            }
            guard !parsedProfiles.isEmpty else { continue }
            for profile in parsedProfiles where profile.isMain {
                mainBotKeys.insert("\(envID)::\(profile.id)")
            }
            let threadsByRaw = threadIndex.byMachineAndRaw[envID] ?? [:]
            let metadataByRaw = threadIndex.metadataByEnvAndRaw[envID] ?? [:]
            let envBots = LiveGoatCoreClientProjections.projectBots(
                parsed: parsedProfiles,
                environmentID: envID,
                threadsByRawID: threadsByRaw,
                metadataByRawID: metadataByRaw,
                inboxItems: inbox
            )
            if !envBots.isEmpty {
                coveredEnvs.insert(envID)
                if let nodeID = nodeIDByEnv[envID] { coveredEnvs.insert(nodeID) }
            }
            for bot in envBots where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted {
                result.append(bot)
            }
        }
        for entry in remotePoolBots where !coveredEnvs.contains(entry.hubNodeID) {
            let parsedProfiles = frames.parsedBotBundle(bundleKey: "hub:\(entry.hubNodeID)", rawJSON: entry.rawJSON)
            guard !parsedProfiles.isEmpty else { continue }
            for profile in parsedProfiles where profile.isMain {
                mainBotKeys.insert("\(entry.hubNodeID)::\(profile.id)")
            }
            let hubThreads = threadIndex.byMachineAndRaw[entry.hubNodeID] ?? [:]
            let hubBots = LiveGoatCoreClientProjections.projectBots(
                parsed: parsedProfiles,
                environmentID: entry.hubNodeID,
                threadsByRawID: hubThreads,
                metadataByRawID: [:],
                inboxItems: inbox
            )
            for bot in hubBots where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted {
                result.append(bot)
            }
        }
        // Promote the main bot to index 0 across the combined multi-host roster so `BotsState`
        // (`BotRosterEntry.entries`) never misclassifies a member bot as `.main`.
        if let mainIdx = result.firstIndex(where: { mainBotKeys.contains("\($0.machineID)::\($0.id)") }), mainIdx > 0 {
            let mainBot = result.remove(at: mainIdx)
            result.insert(mainBot, at: 0)
        }
        return result
    }

    func pruneStaleRemotePoolBots() {
        lock.withLock {
            let activeHubs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard socketIDByEnv[envID] != nil,
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            cachedRemotePoolBotsByHub = cachedRemotePoolBotsByHub.filter { activeHubs.contains($0.key) }
        }
    }

    func hasRemotePoolHubBotsToFetch() -> Bool {
        lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            for envID in machineOrder where connected.contains(envID) {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                let revKey = owner.cacheRevisionKey
                if owner.nodeID != envID, owner.nodeID != localNode,
                   !directOnlineNodes.contains(owner.nodeID),
                   cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey != revKey {
                    return true
                }
            }
            return false
        }
    }

    @discardableResult
    func fetchRemotePoolHubBotsIfNeeded() async -> Bool {
        pruneStaleRemotePoolBots()
        let candidates: [(transportEnvID: String, hubNodeID: String, hubLabel: String, revisionKey: String)] = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            var out: [(String, String, String, String)] = []
            var seenHubs = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                let revKey = owner.cacheRevisionKey
                guard owner.nodeID != envID, owner.nodeID != localNode,
                      !directOnlineNodes.contains(owner.nodeID),
                      cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey != revKey,
                      seenHubs.insert(owner.nodeID).inserted else { continue }
                let label = frames.catalog.fleetPeer(nodeID: owner.nodeID, connectedTransports: connected)?.label ?? owner.nodeID
                out.append((envID, owner.nodeID, label, revKey))
            }
            return out
        }
        var anyUpdated = false
        for candidate in candidates {
            let machineRef = (try? resolveWireMachineRef(targetEnvID: candidate.hubNodeID))
                ?? RemoteMachineWireTarget(nodeID: candidate.hubNodeID, name: candidate.hubLabel)
            let params = LiveGoatCoreClientProjections.encodeJSON(["machine": machineRef.wireObject])
            if let raw = try? await performCanonicalRPC(
                environmentID: candidate.transportEnvID,
                method: "list_bots",
                paramsJSON: params,
                clientRequestID: UUID().uuidString,
                timeoutMs: 3_000
            ) {
                let updated = lock.withLock { () -> Bool in
                    // Only commit if the transport is still online and names the same owner + revision.
                    guard socketIDByEnv[candidate.transportEnvID] != nil,
                          let currentOwner = frames.catalog.poolOwner(for: candidate.transportEnvID),
                          currentOwner.nodeID == candidate.hubNodeID,
                          currentOwner.cacheRevisionKey == candidate.revisionKey else { return false }
                    cachedRemotePoolBotsByHub[candidate.hubNodeID] = (revisionKey: candidate.revisionKey, rawJSON: raw)
                    return true
                }
                if updated { anyUpdated = true }
            }
        }
        return anyUpdated
    }

    func machineDisplayName(for environmentID: String) -> String {
        frames.hostLabel(for: environmentID) ?? lock.withLock { pairedMachines[environmentID]?.displayName } ?? environmentID
    }

    func persistMachinesSnapshot() {
        let snapshot = lock.withLock { machineOrder.compactMap { pairedMachines[$0] } }
        machineStore.savePairedMachines(snapshot)
    }

    func toggleReviewedDiffFileState(key: String) -> Bool {
        lock.withLock {
            if reviewedDiffKeys.contains(key) { reviewedDiffKeys.remove(key); return false }
            reviewedDiffKeys.insert(key); return true
        }
    }

    func rememberTerminalSessions(_ sessions: [TerminalSessionItem]) {
        lock.withLock {
            for s in sessions { cachedTerminals[s.sessionID] = s }
            if cachedTerminals.count > Self.maxCachedTerminals {
                let excess = cachedTerminals.count - Self.maxCachedTerminals
                for key in cachedTerminals.keys.prefix(excess) {
                    cachedTerminals.removeValue(forKey: key)
                }
            }
        }
    }

    func reconcileTerminalSessions(environmentID: String, rawThreadID: String, sessions: [TerminalSessionItem]) {
        lock.withLock {
            let incomingIDs = Set(sessions.map(\.sessionID))
            for (id, existing) in cachedTerminals
                where existing.environmentID == environmentID
                    && HostScopedThreadID.rawThreadID(from: existing.threadID) == rawThreadID
                    && !incomingIDs.contains(id) {
                cachedTerminals.removeValue(forKey: id)
            }
            for s in sessions {
                cachedTerminals[s.sessionID] = s
            }
        }
    }

    func updateCachedTerminalStatus(
        environmentID: String,
        sessionID: String,
        status: TerminalStatus,
        exitCode: Int?
    ) {
        lock.withLock {
            guard let existing = cachedTerminals[sessionID] else { return }
            let resolvedExitCode: Int? = (status == .running || status == .starting)
                ? nil
                : (exitCode ?? existing.exitCode)
            cachedTerminals[sessionID] = TerminalSessionItem(
                sessionID: existing.sessionID,
                environmentID: existing.environmentID.isEmpty ? environmentID : existing.environmentID,
                threadID: existing.threadID,
                cwd: existing.cwd,
                status: status,
                exitCode: resolvedExitCode,
                dimensions: existing.dimensions,
                metadata: existing.metadata,
                reconnectGeneration: existing.reconnectGeneration,
                cursor: existing.cursor,
                outputLines: existing.outputLines
            )
        }
    }

    func clearCachedTerminals(environmentID: String) {
        lock.withLock {
            cachedTerminals = cachedTerminals.filter { $0.value.environmentID != environmentID }
        }
    }

    func connectedEnvironmentIDs() -> [String] {
        lock.withLock {
            machineOrder.filter { socketIDByEnv[$0] != nil }
        }
    }

    func cachedTerminalSession(id: String) -> TerminalSessionItem? {
        lock.withLock { cachedTerminals[id] }
    }

    func removeCachedTerminalSession(id: String) {
        lock.withLock { _ = cachedTerminals.removeValue(forKey: id) }
    }

    func allCachedTerminalSessions() -> [TerminalSessionItem] {
        lock.withLock { Array(cachedTerminals.values) }
    }

    func rememberPullRequests(_ items: [PrSummaryItem]) {
        lock.withLock {
            for item in items { cachedPullRequests[item.prID] = item }
            if cachedPullRequests.count > Self.maxCachedPullRequests {
                let excess = cachedPullRequests.count - Self.maxCachedPullRequests
                for key in cachedPullRequests.keys.prefix(excess) {
                    cachedPullRequests.removeValue(forKey: key)
                }
            }
        }
    }

    func cachedPullRequest(id: String) -> PrSummaryItem? {
        lock.withLock { cachedPullRequests[id] }
    }

    func cachedReviewComments(forPath path: String) -> [PrReviewCommentItem] {
        lock.withLock { cachedReviewCommentsList.filter { $0.path == path } }
    }

    func firstKnownPullRequestRef() -> [String: Any]? {
        lock.withLock {
            guard let pr = cachedPullRequests.values.first else { return nil }
            return ["host": "github.com", "repository": pr.repo, "number": pr.number]
        }
    }

    func pullRequestWireRef(for prID: String) -> [String: Any] {
        if let pr = cachedPullRequest(id: prID) {
            return ["host": "github.com", "repository": pr.repo, "number": pr.number]
        }
        let parts = prID.split(separator: "#", maxSplits: 1)
        let repo = parts.count == 2 ? String(parts[0]) : prID
        let number = parts.count == 2 ? (UInt64(parts[1]) ?? 0) : 0
        return ["host": "github.com", "repository": repo, "number": number]
    }
}

// MARK: - RN-Parity Hot-Shell Snapshot Persistence (256 KiB / 30 machines / 50 cards + bots)

public struct NativeHotShellMachineSummary: Codable, Sendable, Equatable {
    public let id: String
    public let name: String
    public let routeKind: String
    public let hostAddress: String?
    public let waiting: Int
    public let running: Int
}

public struct NativeHotShellCardSummary: Codable, Sendable, Equatable {
    public let id: String
    public let environmentID: String
    public let threadID: String
    public let projectID: String
    public let projectName: String
    public let machineName: String?
    public let title: String
    public let status: String
    public let isPinned: Bool
    public let isOwnedAgent: Bool
    public let unreadCount: Int
    public let updatedAtMs: Int64
    public var preview: String?

    func toThreadSummary(machineName fallbackMachineName: String) -> ThreadSummary {
        let resolvedStatus: ThreadListStatus = switch status {
        case "approval": .approval
        case "input": .input
        case "request": .request
        case "working": .working
        case "waiting": .waiting
        case "failed": .failed
        case "limited": .limited
        default: .ready
        }
        return ThreadSummary(
            id: id,
            title: title,
            projectName: projectName,
            machineName: fallbackMachineName,
            previewText: preview ?? "",
            runState: resolvedStatus.runState,
            unreadCount: unreadCount,
            isPinned: isPinned,
            isArchived: false,
            isOwnedAgent: isOwnedAgent,
            machineID: environmentID,
            status: resolvedStatus,
            projectID: projectID,
            projectTitle: projectName.isEmpty ? nil : projectName,
            updatedAt: updatedAtMs > 0 ? Date(timeIntervalSince1970: Double(updatedAtMs) / 1000.0) : nil
        )
    }
}

public struct NativeHotShellBotSummary: Codable, Sendable, Equatable {
    public let id: String
    public let environmentID: String
    public let name: String
    public let roleSummary: String
    public let activeThreadID: String?
    public let unreadCount: Int
    public let needsYou: Bool
    public let isOwnedAgent: Bool
    public let latestAnswerExcerpt: String?

    func toBotRosterItem() -> BotRosterItem {
        BotRosterItem(
            id: id,
            name: name,
            roleSummary: roleSummary,
            machineID: environmentID,
            activityState: .idle,
            needsYou: needsYou,
            unreadCount: unreadCount,
            activeThreadID: activeThreadID,
            isOwnedAgent: isOwnedAgent,
            latestAnswerExcerpt: latestAnswerExcerpt
        )
    }
}

public struct NativeHotShellInboxCounts: Codable, Sendable, Equatable {
    public let needsYou: Int
    public let unread: Int
}

/// Compact cold-start shell snapshot matching RN `hotShellSnapshotCodec.ts` (`hot-shell:v1`):
/// max 256 KiB JSON UTF-8, max 30 machines, max 50 prioritized cards (pinned > waiting > active > idle),
/// plus cached bot roster summaries so cold launch renders immediately before 0/21 sockets finish connecting.
public struct NativeHotShellSnapshot: Codable, Sendable, Equatable {
    public static let schemaVersion = 1
    public static let maxBytes = 256 * 1024
    public static let maxMachines = 30
    public static let maxCards = 50
    public static let maxBots = 30

    public let schemaVersion: Int
    public let savedAtMs: Int64
    public let activeMachineID: String?
    public var machines: [NativeHotShellMachineSummary]
    public var cards: [NativeHotShellCardSummary]
    public var bots: [NativeHotShellBotSummary]
    public let inboxCounts: NativeHotShellInboxCounts

    static func build(from snapshot: WorkspaceSnapshot, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000.0)) -> NativeHotShellSnapshot {
        let machines = Array(snapshot.machines.prefix(maxMachines)).map { m in
            NativeHotShellMachineSummary(
                id: m.id,
                name: String(m.name.prefix(48)),
                routeKind: m.routeKind.rawValue,
                hostAddress: m.hostAddress.isEmpty ? nil : String(m.hostAddress.prefix(128)),
                waiting: max(0, m.waitingCount ?? 0),
                running: max(0, m.runningCount ?? 0)
            )
        }
        func cardPriority(_ t: ThreadSummary) -> Int {
            if t.isPinned { return 0 }
            if [.approval, .input, .request, .waiting].contains(t.status) { return 1 }
            if t.status == .working { return 2 }
            return 3
        }
        let sortedCards = snapshot.threads
            .filter { !$0.isArchived }
            .sorted { lhs, rhs in
                let lp = cardPriority(lhs)
                let rp = cardPriority(rhs)
                if lp != rp { return lp < rp }
                let lt = lhs.updatedAt?.timeIntervalSince1970 ?? 0
                let rt = rhs.updatedAt?.timeIntervalSince1970 ?? 0
                return lt > rt
            }
            .prefix(maxCards)
            .map { t -> NativeHotShellCardSummary in
                let rawID = HostScopedThreadID.rawThreadID(from: t.id)
                let statusStr: String = switch t.status {
                case .approval: "approval"
                case .input: "input"
                case .request: "request"
                case .working: "working"
                case .waiting: "waiting"
                case .failed: "failed"
                case .limited: "limited"
                case .ready: "ready"
                }
                return NativeHotShellCardSummary(
                    id: t.id,
                    environmentID: t.machineID,
                    threadID: rawID,
                    projectID: t.projectID,
                    projectName: String((t.projectTitle ?? t.projectName).prefix(64)),
                    machineName: String(t.machineName.prefix(48)),
                    title: String(t.title.prefix(120)),
                    status: statusStr,
                    isPinned: t.isPinned,
                    isOwnedAgent: t.isOwnedAgent,
                    unreadCount: max(0, t.unreadCount),
                    updatedAtMs: Int64((t.updatedAt?.timeIntervalSince1970 ?? 0) * 1000.0),
                    preview: t.previewText.isEmpty ? nil : String(t.previewText.prefix(200))
                )
            }
        let bots = Array(snapshot.bots.prefix(maxBots)).map { b in
            NativeHotShellBotSummary(
                id: b.id,
                environmentID: b.machineID,
                name: String(b.name.prefix(48)),
                roleSummary: String(b.roleSummary.prefix(120)),
                activeThreadID: b.activeThreadID,
                unreadCount: max(0, b.unreadCount),
                needsYou: b.needsYou,
                isOwnedAgent: b.isOwnedAgent,
                latestAnswerExcerpt: b.latestAnswerExcerpt.map { String($0.prefix(160)) }
            )
        }
        return NativeHotShellSnapshot(
            schemaVersion: Self.schemaVersion,
            savedAtMs: nowMs,
            activeMachineID: snapshot.activeMachine?.id,
            machines: machines,
            cards: sortedCards,
            bots: bots,
            inboxCounts: NativeHotShellInboxCounts(
                needsYou: max(0, snapshot.needsYouCount),
                unread: snapshot.threads.reduce(0) { $0 + max(0, $1.unreadCount) }
            )
        )
    }

    /// Projects a cold-start `WorkspaceSnapshot` directly from persisted `hot-shell-v1.json`
    /// without opening SQLite, Keychain, or `LiveGoatCoreClient` (used by `WorkspaceViewModel`
    /// when `DeferredLiveGoatCoreClient` has not resolved yet on Frame 0).
    public func toColdWorkspaceSnapshot() -> WorkspaceSnapshot? {
        guard !machines.isEmpty || !cards.isEmpty || !bots.isEmpty else { return nil }
        let machineNameByID = Dictionary(
            machines.map { ($0.id, $0.name) },
            uniquingKeysWith: { first, _ in first }
        )
        let projectedThreads = cards.map { card in
            card.toThreadSummary(
                machineName: card.machineName ?? machineNameByID[card.environmentID] ?? card.environmentID
            )
        }
        let threadCountByMachine: [String: Int] = projectedThreads.reduce(into: [:]) { counts, thread in
            counts[thread.machineID, default: 0] += 1
        }
        let projectedMachines = machines.map { cached in
            let routeKind = ConnectionRouteKind(rawValue: cached.routeKind) ?? .penRelay
            return MachineSummary(
                id: cached.id,
                name: cached.name,
                transportLabel: cached.routeKind,
                status: .connecting,
                activeThreadCount: threadCountByMachine[cached.id] ?? 0,
                routeKind: routeKind,
                hostAddress: cached.hostAddress ?? "",
                waitingCount: cached.waiting,
                runningCount: cached.running
            )
        }
        let activeMachine = activeMachineID.flatMap { id in
            projectedMachines.first(where: { $0.id == id })
        } ?? projectedMachines.first
        let projectedBots = bots.map { $0.toBotRosterItem() }
        return WorkspaceSnapshot(
            accountInitials: "G2",
            activeMachine: activeMachine,
            machines: projectedMachines,
            bots: projectedBots,
            threads: projectedThreads,
            inboxItems: [],
            librarySections: LiveGoatCoreClientProjections.defaultLibrarySections(
                threadCount: projectedThreads.count,
                machineCount: projectedMachines.count
            )
        )
    }

    func removingMachine(id: String) -> NativeHotShellSnapshot {
        NativeHotShellSnapshot(
            schemaVersion: schemaVersion,
            savedAtMs: savedAtMs,
            activeMachineID: activeMachineID == id ? nil : activeMachineID,
            machines: machines.filter { $0.id != id },
            cards: cards.filter { $0.environmentID != id },
            bots: bots.filter { $0.environmentID != id },
            inboxCounts: inboxCounts
        )
    }

    /// Multi-pass compaction guaranteeing encoded UTF-8 JSON stays `<= maxBytes` (RN `compactHotShellSnapshot`).
    public func compactedData(maxBytes: Int = NativeHotShellSnapshot.maxBytes) -> (snapshot: NativeHotShellSnapshot, data: Data)? {
        let budget = max(256, maxBytes)
        let encoder = JSONEncoder()
        var candidate = self
        if candidate.machines.count > Self.maxMachines {
            candidate.machines = Array(candidate.machines.prefix(Self.maxMachines))
        }
        if candidate.cards.count > Self.maxCards {
            candidate.cards = Array(candidate.cards.prefix(Self.maxCards))
        }
        if candidate.bots.count > Self.maxBots {
            candidate.bots = Array(candidate.bots.prefix(Self.maxBots))
        }
        guard var data = try? encoder.encode(candidate) else { return nil }
        if data.count <= budget { return (candidate, data) }

        // Pass 1: drop optional card previews and bot excerpts
        candidate.cards = candidate.cards.map { var c = $0; c.preview = nil; return c }
        candidate.bots = candidate.bots.map {
            NativeHotShellBotSummary(
                id: $0.id, environmentID: $0.environmentID, name: $0.name, roleSummary: "",
                activeThreadID: $0.activeThreadID, unreadCount: $0.unreadCount, needsYou: $0.needsYou,
                isOwnedAgent: $0.isOwnedAgent, latestAnswerExcerpt: nil
            )
        }
        if let d = try? encoder.encode(candidate) { data = d }
        if data.count <= budget { return (candidate, data) }

        // Pass 2: halve lower-priority cards until within budget
        while !candidate.cards.isEmpty && data.count > budget {
            candidate.cards = Array(candidate.cards.prefix(candidate.cards.count / 2))
            if let d = try? encoder.encode(candidate) { data = d } else { break }
        }
        if data.count <= budget { return (candidate, data) }

        // Pass 3: trim bots
        while !candidate.bots.isEmpty && data.count > budget {
            candidate.bots = Array(candidate.bots.prefix(candidate.bots.count / 2))
            if let d = try? encoder.encode(candidate) { data = d } else { break }
        }
        if data.count <= budget { return (candidate, data) }

        // Pass 4: trim machines
        while !candidate.machines.isEmpty && data.count > budget {
            candidate.machines = Array(candidate.machines.prefix(candidate.machines.count / 2))
            if let d = try? encoder.encode(candidate) { data = d } else { break }
        }
        return (candidate, data)
    }
}

/// Thread-safe disk or in-memory persistence store for `NativeHotShellSnapshot`.
public final class NativeHotShellSnapshotStore: @unchecked Sendable {
    private let fileURL: URL?
    private let lock = NSLock()
    private let ioQueue = DispatchQueue(label: "si.goat.native.hot-shell-store", qos: .utility)
    private var memorySnapshot: NativeHotShellSnapshot?

    public init(fileURL: URL?) {
        self.fileURL = fileURL
    }

    public static func inMemory() -> NativeHotShellSnapshotStore {
        NativeHotShellSnapshotStore(fileURL: nil)
    }

    public static func liveDefault(bundleIdentifier: String) -> NativeHotShellSnapshotStore {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let safeBundle = bundleIdentifier.isEmpty ? "si.goat.mobile" : bundleIdentifier
        let url = base
            .appendingPathComponent("goat-hot-shell-\(safeBundle)", isDirectory: true)
            .appendingPathComponent("hot-shell-v1.json")
        return NativeHotShellSnapshotStore(fileURL: url)
    }

    public func readSync() -> NativeHotShellSnapshot? {
        if let cached = lock.withLock({ memorySnapshot }) {
            return cached
        }
        guard let fileURL,
              let data = try? Data(contentsOf: fileURL),
              data.count <= NativeHotShellSnapshot.maxBytes * 2,
              let decoded = try? JSONDecoder().decode(NativeHotShellSnapshot.self, from: data),
              decoded.schemaVersion == NativeHotShellSnapshot.schemaVersion else {
            return nil
        }
        lock.withLock { memorySnapshot = decoded }
        return decoded
    }

    public func writeSync(_ snapshot: NativeHotShellSnapshot, maxBytes: Int = NativeHotShellSnapshot.maxBytes) {
        guard let compacted = snapshot.compactedData(maxBytes: maxBytes) else { return }
        lock.withLock { memorySnapshot = compacted.snapshot }
        guard let fileURL else { return }
        let dir = fileURL.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? compacted.data.write(to: fileURL, options: [.atomic])
    }

    public func writeAsync(_ snapshot: NativeHotShellSnapshot, maxBytes: Int = NativeHotShellSnapshot.maxBytes) {
        ioQueue.async { [weak self] in
            self?.writeSync(snapshot, maxBytes: maxBytes)
        }
    }

    public func clearSync() {
        lock.withLock { memorySnapshot = nil }
        if let fileURL {
            try? FileManager.default.removeItem(at: fileURL)
        }
    }
}
