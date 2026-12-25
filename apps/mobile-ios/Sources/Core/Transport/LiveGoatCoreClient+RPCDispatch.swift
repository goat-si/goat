import Foundation

extension LiveGoatCoreClient {
    private static func unwrapStructuredRPCError(_ error: any Error, method: String? = nil, preserveStructuredReason: Bool) -> any Error {
        if let structured = error as? LiveStructuredRPCError, !preserveStructuredReason {
            // Without this reason a message that may have arrived reads as refused.
            if method == "send_input", isUnknownOutcome(structured) { return structured }
            return GoatCoreError.rpcFailure(message: structured.message)
        }
        return error
    }

    /// The host, or the hub in front of it, cannot tell whether the request got there.
    static func isUnknownOutcome(_ error: any Error) -> Bool {
        ["unknown_outcome", "outcome_unknown"].contains((error as? LiveStructuredRPCError)?.reason)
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
        try MobileWireRoutingBridge.resolveWireMachineRef(targetEnvID: targetEnvID, pairedHosts: pairedWireHostsSnapshot())
    }

    func resolvePenHttpTarget(targetEnvID: String, routePath: String, fleetHub: String? = nil) throws -> MobileWirePenHttpTarget {
        try MobileWireRoutingBridge.resolvePenHttpTarget(
            targetEnvID: targetEnvID, routePath: routePath, pairedHosts: pairedWireHostsSnapshot(), fleetHub: fleetHub
        )
    }

    func performCanonicalRPCWithStructuredError(
        environmentID: String, method: String, paramsJSON: String,
        clientRequestID: String? = nil, timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs, expectedSocketID: String? = nil
    ) async throws -> String? {
        try await performCanonicalRPCInternal(
            environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID,
            timeoutMs: timeoutMs, expectedSocketID: expectedSocketID, preserveStructuredReason: true
        )
    }

    func performCanonicalRPC(
        environmentID: String, method: String, paramsJSON: String,
        clientRequestID: String? = nil, timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs, expectedSocketID: String? = nil
    ) async throws -> String? {
        try await performCanonicalRPCInternal(
            environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID,
            timeoutMs: timeoutMs, expectedSocketID: expectedSocketID, preserveStructuredReason: false
        )
    }

    /// Strict allowlist of pure read-only RPCs eligible for global single-flight deduplication.
    private static let singleFlightReadOnlyMethods: Set<String> = [
        "query_usage", "read_page", "get_turn_item", "search_threads",
        "workspace_list_entries", "workspace_read_file", "workspace_search_entries", "browse_directory",
        "list_refs", "git_status", "vcs_diff", "vcs_diff_file_contents", "vcs_patch", "terminal_list",
        "list_scheduled_tasks", "read_appearance", "computer_use_permissions",
        "pull_request_list", "pull_request_get", "pull_request_capabilities", "pull_request_timeline",
        "pull_request_diff", "pull_request_viewed_files", "pull_request_linked_threads", "pull_request_search",
        "pull_request_label_candidates", "pull_request_reviewer_candidates", "pull_request_check_log",
        "thread_pull_request", "forge_providers", "artifact_list", "artifact_get", "artifact_read_text",
        "memory_list_files", "memory_read_file", "memory_list_history_runs", "memory_effective_prompt",
        "memory_external_sources", "memory_search", "get_machine_new_thread_options",
    ]

    private static func normalizedSingleFlightKey(
        environmentID: String, socketID: String, method: String, paramsJSON: String
    ) -> ReadRPCFlightKey? {
        guard singleFlightReadOnlyMethods.contains(method) else { return nil }
        let trimmed = paramsJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.contains("\"refresh\":true") || trimmed.contains("\"refresh\": true") { return nil }
        let normalizedParams: String
        if trimmed.isEmpty || trimmed == "{}" {
            normalizedParams = "{}"
        } else if let obj = LiveGoatCoreClientProjections.parseJSONObject(trimmed) {
            if (obj["refresh"] as? Bool) == true { return nil }
            normalizedParams = LiveGoatCoreClientProjections.encodeJSON(obj)
        } else {
            normalizedParams = trimmed
        }
        return ReadRPCFlightKey(environmentID: environmentID, socketID: socketID, method: method, paramsJSON: normalizedParams)
    }

    /// The flags of the host that would carry the frame. The other gates wait for a complete host status. The branch frames
    /// open on the first status that says so, and stay closed until one does.
    private func gateFlags(for method: String, through transportEnvID: String) -> MobileWireRemoteCommandGateFlags? {
        MobileWireRemoteBranching.gatedMethods.contains(method)
            ? frames.catalog.remoteCommandGateFlags(for: transportEnvID)
            : frames.catalog.effectiveRemoteCommandGateFlags(for: transportEnvID)
    }

    private func isPhoneAllowed(_ method: String, paramsJSON: String, through transportEnvID: String) -> Bool {
        MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(
            method, paramsJSON: paramsJSON, gateFlags: gateFlags(for: method, through: transportEnvID)
        )
    }

    struct CanonicalRPCRoute: Sendable {
        let transportEnvironmentID: String
        let socketID: String
        let paramsJSON: String
        let isRelayed: Bool
    }

    /// Resolves direct or Hub-relayed transport routing using canonical R-19A Rust FFI
    /// (`wireBuildRoutedRpcEnvelopeWithGates` + `wireCheckRemoteCommandGate` + phone 1-hop policy).
    func resolveCanonicalRPCRoute(
        environmentID: String, method: String, paramsJSON: String, clientRequestID: String? = nil
    ) throws -> CanonicalRPCRoute {
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedEnv.isEmpty else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }

        if let composite = TerminalLauncherLogic.parseRemoteMachineKey(trimmedEnv) {
            let hubEnv = composite.environmentId, peerNode = composite.nodeId
            guard isPhoneAllowed(method, paramsJSON: paramsJSON, through: hubEnv) else {
                throw GoatCoreError.environmentOffline(environmentID: trimmedEnv)
            }
            guard let hubSocket = lock.withLock({ (!revokedEnvIDs.contains(hubEnv)) ? socketIDByEnv[hubEnv] : nil }) else {
                throw GoatCoreError.environmentOffline(environmentID: hubEnv)
            }
            let peerLabel = frames.catalog.fleetPeer(nodeID: peerNode)?.label ?? peerNode
            let routedParams = try buildRelayedParamsWithR19A(
                method: method, paramsJSON: paramsJSON, targetNodeID: peerNode, targetMachineName: peerLabel,
                transportEnvID: hubEnv, clientRequestID: clientRequestID, offlineTargetEnv: trimmedEnv
            )
            return CanonicalRPCRoute(transportEnvironmentID: hubEnv, socketID: hubSocket, paramsJSON: routedParams, isRelayed: true)
        }

        let (isRevoked, directSocket, connectedSet, pairedNodeID): (Bool, String?, Set<String>, String?) = lock.withLock {
            let revoked = revokedEnvIDs.contains(trimmedEnv)
                || pairedMachines.values.contains(where: { $0.nodeID == trimmedEnv && revokedEnvIDs.contains($0.environmentID) })
            let direct = (!revoked) ? socketIDByEnv[trimmedEnv] : nil
            let connected = Set(socketIDByEnv.keys.filter { !revokedEnvIDs.contains($0) })
            return (revoked, direct, connected, pairedMachines[trimmedEnv]?.nodeID)
        }
        if isRevoked { throw GoatCoreError.environmentOffline(environmentID: trimmedEnv) }
        if let directSocket {
            let validatedParams = try validateDirectSocketParamsWithR19A(
                method: method, paramsJSON: paramsJSON, transportEnvID: trimmedEnv, clientRequestID: clientRequestID
            )
            return CanonicalRPCRoute(transportEnvironmentID: trimmedEnv, socketID: directSocket, paramsJSON: validatedParams, isRelayed: false)
        }

        let peer = frames.catalog.fleetPeer(nodeID: trimmedEnv, connectedTransports: connectedSet)
            ?? pairedNodeID.flatMap { frames.catalog.fleetPeer(nodeID: $0, connectedTransports: connectedSet) }
        if let peer, peer.isEnabled, peer.isOnline, peer.transportEnvironmentID != trimmedEnv,
           connectedSet.contains(peer.transportEnvironmentID),
           isPhoneAllowed(method, paramsJSON: paramsJSON, through: peer.transportEnvironmentID),
           let hubSocket = lock.withLock({ (!revokedEnvIDs.contains(peer.transportEnvironmentID)) ? socketIDByEnv[peer.transportEnvironmentID] : nil }) {
            let routedParams = try buildRelayedParamsWithR19A(
                method: method, paramsJSON: paramsJSON, targetNodeID: peer.nodeID, targetMachineName: peer.label,
                transportEnvID: peer.transportEnvironmentID, clientRequestID: clientRequestID, offlineTargetEnv: trimmedEnv
            )
            return CanonicalRPCRoute(transportEnvironmentID: peer.transportEnvironmentID, socketID: hubSocket, paramsJSON: routedParams, isRelayed: true)
        }
        throw GoatCoreError.environmentOffline(environmentID: trimmedEnv)
    }

    private func buildRelayedParamsWithR19A(
        method: String, paramsJSON: String, targetNodeID: String, targetMachineName: String,
        transportEnvID: String, clientRequestID: String?, offlineTargetEnv: String
    ) throws -> String {
        let gateFlags = gateFlags(for: method, through: transportEnvID)
        do {
            let envelope = try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
                method: method, paramsJSON: paramsJSON, targetNodeID: targetNodeID,
                targetMachineName: targetMachineName, transportEnvID: transportEnvID,
                reqID: "route-rpc", clientRequestID: clientRequestID ?? "route-cid", gateFlags: gateFlags
            )
            return envelope.paramsJSON
        } catch let routedError as MobileWireRoutedRpcError {
            switch routedError {
            case .remoteCapabilityBlocked(_, _, _, let reason, let detail):
                throw LiveStructuredRPCError(reason: reason, message: detail)
            case .localOnlyRemoteAttempt, .remoteUnsupported, .unknownRemoteMethod:
                throw GoatCoreError.environmentOffline(environmentID: offlineTargetEnv)
            default:
                throw LiveHostRpcSessionCoordinator.mapRoutedRpcError(routedError)
            }
        }
    }

    /// Validates direct-socket RPC params through canonical R-19A Rust FFI:
    /// - Strips redundant self-`machine` on local `OptionalMachineRef` frames.
    /// - Rejects `LocalOnly` / `MachineScopedButRefused`, conflated Pen node IDs, `"machine": null`,
    ///   and outdated-host remote gates on pre-routed remote `machine` frames (never swallowing errors).
    private func validateDirectSocketParamsWithR19A(
        method: String, paramsJSON: String, transportEnvID: String, clientRequestID: String?
    ) throws -> String {
        // Exempt standalone `notes.*` and Swift-fallback extension methods (`decision.list`, `cancel_worktree_setup`)
        // that are intentionally outside Rust's `ClientFrame` table and handle host `bad_frame` fallbacks locally.
        guard !method.hasPrefix("notes."),
              method != "decision.list",
              method != "mark_group_read",
              method != "cancel_worktree_setup" else { return paramsJSON }
        let normalized = paramsJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "{}" : paramsJSON
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(normalized) else { return paramsJSON }
        guard let rawMachine = obj["machine"] else { return paramsJSON }
        if rawMachine is NSNull {
            return try buildRelayedParamsWithR19A(
                method: method, paramsJSON: normalized, targetNodeID: transportEnvID,
                targetMachineName: machineDisplayName(for: transportEnvID),
                transportEnvID: transportEnvID, clientRequestID: clientRequestID, offlineTargetEnv: transportEnvID
            )
        }
        guard let machineObj = rawMachine as? [String: Any],
              let nodeID = (machineObj["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !nodeID.isEmpty else {
            return try buildRelayedParamsWithR19A(
                method: method, paramsJSON: normalized, targetNodeID: transportEnvID,
                targetMachineName: machineDisplayName(for: transportEnvID),
                transportEnvID: transportEnvID, clientRequestID: clientRequestID, offlineTargetEnv: transportEnvID
            )
        }
        let name = (machineObj["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let displayName = (name?.isEmpty == false) ? name! : nodeID
        if nodeID == transportEnvID {
            guard MobileWireRoutingBridge.classifyClientFrameMachineSupport(method) != nil else { return paramsJSON }
            return try buildRelayedParamsWithR19A(
                method: method, paramsJSON: normalized, targetNodeID: transportEnvID, targetMachineName: displayName,
                transportEnvID: transportEnvID, clientRequestID: clientRequestID, offlineTargetEnv: transportEnvID
            )
        }
        // Pre-routed remote machine on a connected Hub socket: enforce R-19A remote method & gate rules.
        if !MobileWireRoutingBridge.isValidHostEnvironmentID(nodeID) {
            let isPairedPenNode = lock.withLock { pairedMachines.values.contains(where: { $0.nodeID == nodeID }) }
            let isAdvertisedPeer = !isPairedPenNode && frames.catalog.fleetPeer(nodeID: nodeID) != nil
            if isAdvertisedPeer {
                let hostFlags = gateFlags(for: method, through: transportEnvID)
                guard MobileWireRoutingBridge.methodSupportsRemoteMachine(method, gateFlags: hostFlags),
                      !MobileWireRemoteBranching.gatedMethods.contains(method)
                        || isPhoneAllowed(method, paramsJSON: normalized, through: transportEnvID) else {
                    throw GoatCoreError.environmentOffline(environmentID: nodeID)
                }
                if let gateFlags = hostFlags {
                    let probeTarget = RemoteMachineWireTarget(nodeID: "remote-peer-check", name: displayName)
                    if let block = try MobileWireRoutingBridge.checkRemoteCommandGate(
                        method: method, paramsJSON: normalized, machine: probeTarget, gateFlags: gateFlags
                    ) {
                        throw LiveStructuredRPCError(reason: block.reason, message: block.detailMessage)
                    }
                }
                return paramsJSON
            }
        }
        return try buildRelayedParamsWithR19A(
            method: method, paramsJSON: normalized, targetNodeID: nodeID, targetMachineName: displayName,
            transportEnvID: transportEnvID, clientRequestID: clientRequestID, offlineTargetEnv: nodeID
        )
    }

    private func performCanonicalRPCInternal(
        environmentID: String, method: String, paramsJSON: String, clientRequestID: String?,
        timeoutMs: UInt64, expectedSocketID: String?, preserveStructuredReason: Bool
    ) async throws -> String? {
        let route: CanonicalRPCRoute
        do {
            route = try resolveCanonicalRPCRoute(
                environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID
            )
        } catch {
            throw Self.unwrapStructuredRPCError(error, preserveStructuredReason: preserveStructuredReason)
        }
        let transportEnvID = route.transportEnvironmentID, socketID = route.socketID, effectiveParamsJSON = route.paramsJSON
        if let expectedSocketID, socketID != expectedSocketID {
            throw GoatCoreError.environmentOffline(environmentID: transportEnvID)
        }
        socketGovernor.touchDirectActivity(environmentID: transportEnvID)
        if let flightKey = Self.normalizedSingleFlightKey(
            environmentID: transportEnvID, socketID: socketID, method: method, paramsJSON: effectiveParamsJSON
        ) {
            return try await performSingleFlightReadRPC(
                key: flightKey, paramsJSON: effectiveParamsJSON, clientRequestID: clientRequestID,
                timeoutMs: timeoutMs, preserveStructuredReason: preserveStructuredReason
            )
        }

        let quotaToken = try frames.rpcSession.beginPendingRequest(
            environmentID: transportEnvID, socketID: socketID, method: method,
            paramsJSON: effectiveParamsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
        )
        defer { frames.rpcSession.completePendingRequest(environmentID: transportEnvID, requestID: quotaToken) }
        let requestID = try bridge.sendRpcRequest(
            socketID: socketID, environmentID: transportEnvID, method: method,
            paramsJSON: effectiveParamsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
        )
        let timeoutTask = Task { [weak self] in
            guard (try? await Task.sleep(nanoseconds: timeoutMs * 1_000_000)) != nil else { return }
            self?.bridge.cancelRpcRequest(requestID: requestID)
            self?.resolvePendingRPCOnly(requestID: requestID, result: .failure(GoatCoreError.rpcFailure(message: "RPC '\(method)' timed out after \(timeoutMs)ms.")))
        }
        defer { timeoutTask.cancel() }

        do {
            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    let immediate: Result<String?, any Error>? = lock.withLock {
                        if let early = earlyRPCResponses.removeValue(forKey: requestID) {
                            earlyRPCOrder.removeAll { $0 == requestID }; return early
                        }
                        if Task.isCancelled { return .failure(CancellationError()) }
                        guard socketIDByEnv[transportEnvID] == socketID else {
                            return .failure(GoatCoreError.environmentOffline(environmentID: transportEnvID))
                        }
                        pendingRPCs[requestID] = (environmentID: transportEnvID, continuation: continuation)
                        return nil
                    }
                    if let immediate { continuation.resume(with: immediate) }
                }
            } onCancel: { [weak self] in
                self?.bridge.cancelRpcRequest(requestID: requestID)
                self?.resolvePendingRPCOnly(requestID: requestID, result: .failure(CancellationError()))
            }
        } catch {
            throw Self.unwrapStructuredRPCError(error, method: method, preserveStructuredReason: preserveStructuredReason)
        }
    }

    func finishSharedFlightLocked(_ flight: SharedReadRPCFlight, result: Result<String?, any Error>) -> [CheckedContinuation<String?, any Error>] {
        guard flight.completedResult == nil else { return [] }
        flight.completedResult = result
        flight.isSending = false
        if inFlightReadRPCs[flight.key] === flight { inFlightReadRPCs.removeValue(forKey: flight.key) }
        if let reqID = flight.requestID, sharedFlightByRequestID[reqID] === flight { sharedFlightByRequestID.removeValue(forKey: reqID) }
        let waiters = Array(flight.waiters.values)
        flight.waiters.removeAll()
        return waiters
    }

    private func performSingleFlightReadRPC(
        key: ReadRPCFlightKey, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64, preserveStructuredReason: Bool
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
            var quotaToken: String?
            do {
                let token = try frames.rpcSession.beginPendingRequest(
                    environmentID: key.environmentID, socketID: key.socketID, method: key.method,
                    paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: sendTimeoutMs
                )
                quotaToken = token
                let requestID = try bridge.sendRpcRequest(
                    socketID: key.socketID, environmentID: key.environmentID, method: key.method,
                    paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: sendTimeoutMs
                )
                frames.rpcSession.bindExternalRequestID(requestID, environmentID: key.environmentID, quotaToken: token)
                quotaToken = nil
                let immediate: (Result<String?, any Error>, [CheckedContinuation<String?, any Error>], String?)? = lock.withLock {
                    flight.isSending = false
                    flight.requestID = requestID
                    if let alreadyDone = flight.completedResult {
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        return (alreadyDone, [], requestID)
                    }
                    if let early = earlyRPCResponses.removeValue(forKey: requestID) {
                        earlyRPCOrder.removeAll { $0 == requestID }
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        return (early, finishSharedFlightLocked(flight, result: early), nil)
                    }
                    guard socketIDByEnv[key.environmentID] == key.socketID else {
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        let err: Result<String?, any Error> = .failure(GoatCoreError.environmentOffline(environmentID: key.environmentID))
                        return (err, finishSharedFlightLocked(flight, result: err), requestID)
                    }
                    sharedFlightByRequestID[requestID] = flight
                    return nil
                }
                if let (result, joinedWaiters, cancelReqID) = immediate {
                    frames.rpcSession.completeExternalRequestID(requestID)
                    if let cancelReqID { bridge.cancelRpcRequest(requestID: cancelReqID) }
                    joinedWaiters.forEach { $0.resume(with: result) }
                    switch result {
                    case .success(let value): return value
                    case .failure(let err): throw Self.unwrapStructuredRPCError(err, preserveStructuredReason: preserveStructuredReason)
                    }
                }
            } catch {
                if let quotaToken { frames.rpcSession.completePendingRequest(environmentID: key.environmentID, requestID: quotaToken) }
                let joinedWaiters: [CheckedContinuation<String?, any Error>] = lock.withLock {
                    flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                    return finishSharedFlightLocked(flight, result: .failure(error))
                }
                joinedWaiters.forEach { $0.resume(throwing: error) }
                throw Self.unwrapStructuredRPCError(error, preserveStructuredReason: preserveStructuredReason)
            }
        }

        let timeoutTask = Task { [weak self] in
            guard (try? await Task.sleep(nanoseconds: timeoutMs * 1_000_000)) != nil else { return }
            self?.cancelSingleFlightWaiter(flight: flight, waiterID: waiterID, error: GoatCoreError.rpcFailure(message: "RPC '\(key.method)' timed out after \(timeoutMs)ms."))
        }
        defer { timeoutTask.cancel() }

        do {
            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    let (immediateResult, cancelRequestID): (Result<String?, any Error>?, String?) = lock.withLock {
                        flight.pendingRegistrations = max(0, flight.pendingRegistrations - 1)
                        if Task.isCancelled {
                            var reqToCancel: String?
                            if flight.completedResult == nil, !flight.isSending, flight.waiters.isEmpty, flight.pendingRegistrations == 0 {
                                reqToCancel = flight.requestID
                                _ = finishSharedFlightLocked(flight, result: .failure(CancellationError()))
                            }
                            return (.failure(CancellationError()), reqToCancel)
                        }
                        if let done = flight.completedResult { return (done, nil) }
                        guard socketIDByEnv[key.environmentID] == key.socketID else {
                            return (.failure(GoatCoreError.environmentOffline(environmentID: key.environmentID)), nil)
                        }
                        flight.waiters[waiterID] = continuation
                        return (nil, nil)
                    }
                    if let cancelRequestID {
                        frames.rpcSession.completeExternalRequestID(cancelRequestID)
                        bridge.cancelRpcRequest(requestID: cancelRequestID)
                    }
                    if let immediateResult { continuation.resume(with: immediateResult) }
                }
            } onCancel: { [weak self] in
                self?.cancelSingleFlightWaiter(flight: flight, waiterID: waiterID, error: CancellationError())
            }
        } catch {
            throw Self.unwrapStructuredRPCError(error, preserveStructuredReason: preserveStructuredReason)
        }
    }

    private func cancelSingleFlightWaiter(flight: SharedReadRPCFlight, waiterID: UUID, error: any Error) {
        let (continuation, cancelRequestID): (CheckedContinuation<String?, any Error>?, String?) = lock.withLock {
            let cont = flight.waiters.removeValue(forKey: waiterID)
            var reqToCancel: String?
            if flight.completedResult == nil, !flight.isSending, flight.waiters.isEmpty, flight.pendingRegistrations == 0 {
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
        try bridge.sendRawText(socketID: try requireAttachedSocket(for: environmentID), text: frameJSON)
    }

    func requireAttachedSocket(for environmentID: String) throws -> String {
        guard let socketID = lock.withLock({ socketIDByEnv[environmentID] }) else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        return socketID
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if isPinned {
            let firstKey = frames.pinnedEntriesInOrder(forMachineID: target.remoteMachineNodeID ?? target.transportEnvironmentID).first?.pinOrderKey
            params["orderKey"] = Self.pinOrderKeyBetween(before: nil, after: firstKey) ?? Self.pinOrderKeyBetween(before: nil, after: nil) ?? "n"
        }
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: isPinned ? "pin_thread" : "unpin_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID, fallbackPinned: isPinned, fallbackArchived: nil
        )
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteDeleteArchive)
        var params: [String: Any] = ["threadId": target.rawThreadID, "archived": isArchived]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "archive_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID, fallbackPinned: nil, fallbackArchived: isArchived
        )
    }
}
