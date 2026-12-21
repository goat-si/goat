import Foundation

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

    /// Exact Rust-contract + `phone_policy.rs` allowlist of RPC methods that BOTH declare `machine`
    /// in `crates/goat2-contracts/src/subscribe/` AND are permitted with `machine: Some(_)` on paired
    /// phone sockets (never `deny_unknown_fields`-rejected, never silently executed on the Hub, never
    /// `PhoneFramePolicy::LocalUiOnly`).
    static let phoneAllowedRemoteMachineMethods: Set<String> = [
        // Thread control & reads (`thread_commands.rs` + `dispatch.rs`)
        "read_page", "history_backfill", "find_in_thread", "get_turn_item", "list_queued",
        "send_input", "start_thread", "stop_thread", "stop_held_turn", "stop_agents",
        "resolve_request", "answer_secret_request", "handoff_take_over", "handoff_worktree",
        "resume_queue", "hold_queue", "edit_queued", "cancel_queued", "reorder_queued", "promote_to_steer",
        "change_thread", "rename_thread", "regenerate_thread_title", "archive_thread", "delete_thread",
        "settle_thread", "unsettle_thread", "snooze_thread", "unsnooze_thread", "set_auto_settle",
        "pin_thread", "unpin_thread", "reorder_pinned_thread", "set_thread_parent",
        "fork_thread", "merge_back", "create_side_chat", "pre_compact_fork", "retry_thread",
        "mark_read", "goal_control", "persistence_control", "create_asset_url", "stop_computer_use",
        // Machine / fleet & thread boards
        "open_machine", "get_machine_new_thread_options", "set_machine_interest", "board_action",
        // Remote panel workspace & terminals (`remote_panel.rs`)
        "workspace_list_entries", "workspace_read_file", "workspace_write_file", "workspace_create_directory",
        "workspace_asset_url", "workspace_git_status", "workspace_search_entries", "workspace_search_contents",
        "get_thread_workspace_status", "restore_thread_workspace", "change_thread_workspace",
        "terminal_list", "terminal_open", "terminal_open_tui", "terminal_close", "terminal_clear",
        "terminal_restart", "terminal_input", "terminal_resize",
        // Remote panel Git / VCS / PRs / Issues (`remote_panel.rs`)
        "list_refs", "git_status", "vcs_commits", "vcs_diff", "vcs_diff_file_contents", "vcs_patch",
        "vcs_refresh_upstream", "git_run_action", "git_pull", "git_init", "git_apply_patch",
        "git_create_branch", "git_checkout_branch", "git_prepare_pull_request_thread", "publish_repository",
        "pull_request_list", "pull_request_search", "pull_request_get", "pull_request_capabilities",
        "pull_request_reviewer_candidates", "pull_request_label_candidates", "pull_request_base_candidates",
        "pull_request_milestone_candidates", "pull_request_assignee_candidates", "pull_request_check_log",
        "pull_request_workflow_runs", "pull_request_deployments", "pull_request_timeline", "pull_request_viewed_files",
        "pull_request_diff", "pull_request_diff_file_contents", "pull_request_linked_threads", "thread_pull_request",
        "watch_thread_pull_request", "pull_request_run_action", "pull_request_update", "pull_request_comment",
        "pull_request_update_comment", "pull_request_submit_review", "pull_request_reply_thread",
        "pull_request_set_thread_resolution", "pull_request_set_reaction", "pull_request_set_file_viewed",
        "pull_request_request_reviewers", "pull_request_set_milestone", "pull_request_set_assignees", "pull_request_set_labels",
        "issue_get", "issue_comments", "issue_search", "issue_write",
        // Remote Live View (`remote_panel.rs`)
        "live_view_take_control", "live_view_release_control", "live_view_input", "live_view_navigate", "live_view_close_tab",
    ]

    /// Methods allowed with `machine: Some(_)` on paired phones ONLY when scoped to a thread
    /// (`phone_policy.rs:84` `ForgeProviders`, `:470` `RescanGlobalSkills`,
    /// `client_frame_machines.rs:268` `RemoveWorktree`).
    static let threadScopedRemoteMachineMethods: Set<String> = [
        "forge_providers",
        "rescan_global_skills",
        "remove_worktree",
    ]

    static func isPhoneAllowedRemoteMachineMethod(_ method: String, paramsJSON: String) -> Bool {
        if phoneAllowedRemoteMachineMethods.contains(method) {
            return true
        }
        if threadScopedRemoteMachineMethods.contains(method),
           let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
           let tid = (obj["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !tid.isEmpty {
            return true
        }
        return false
    }

    struct CanonicalRPCRoute: Sendable {
        let transportEnvironmentID: String
        let socketID: String
        let paramsJSON: String
        let isRelayed: Bool
    }

    /// Resolves direct or Hub-relayed transport routing for `performCanonicalRPCInternal`.
    /// When `environmentID` targets an online fleet peer (or `goat2-fleet-remote:<hub>:<peer>`),
    /// routes over the peer's connected Hub socket and injects `"machine": { nodeId, name }` ONLY
    /// when `method` is in `phoneAllowedRemoteMachineMethods` (or thread-scoped conditional set).
    /// Host-local, `LocalUiOnly`, and non-`machine` RPCs fail closed with `.environmentOffline`.
    func resolveCanonicalRPCRoute(
        environmentID: String,
        method: String,
        paramsJSON: String
    ) throws -> CanonicalRPCRoute {
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedEnv.isEmpty else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }

        if let composite = TerminalLauncherLogic.parseRemoteMachineKey(trimmedEnv) {
            guard Self.isPhoneAllowedRemoteMachineMethod(method, paramsJSON: paramsJSON) else {
                throw GoatCoreError.environmentOffline(environmentID: trimmedEnv)
            }
            let hubEnv = composite.environmentId
            let peerNode = composite.nodeId
            guard let hubSocket = lock.withLock({ (!revokedEnvIDs.contains(hubEnv)) ? socketIDByEnv[hubEnv] : nil }) else {
                throw GoatCoreError.environmentOffline(environmentID: hubEnv)
            }
            let peerLabel = frames.catalog.fleetPeer(nodeID: peerNode)?.label ?? peerNode
            let injected = Self.injectRemoteMachineWireIfAbsent(
                paramsJSON: paramsJSON,
                nodeID: peerNode,
                name: peerLabel
            )
            return CanonicalRPCRoute(
                transportEnvironmentID: hubEnv,
                socketID: hubSocket,
                paramsJSON: injected,
                isRelayed: true
            )
        }

        let (isRevoked, directSocket, connectedSet, pairedNodeID): (Bool, String?, Set<String>, String?) = lock.withLock {
            let revoked = revokedEnvIDs.contains(trimmedEnv)
                || pairedMachines.values.contains(where: { $0.nodeID == trimmedEnv && revokedEnvIDs.contains($0.environmentID) })
            let direct = (!revoked) ? socketIDByEnv[trimmedEnv] : nil
            let connected = Set(socketIDByEnv.keys.filter { !revokedEnvIDs.contains($0) })
            let nodeID = pairedMachines[trimmedEnv]?.nodeID
            return (revoked, direct, connected, nodeID)
        }
        if isRevoked {
            throw GoatCoreError.environmentOffline(environmentID: trimmedEnv)
        }
        if let directSocket {
            return CanonicalRPCRoute(
                transportEnvironmentID: trimmedEnv,
                socketID: directSocket,
                paramsJSON: paramsJSON,
                isRelayed: false
            )
        }

        guard Self.isPhoneAllowedRemoteMachineMethod(method, paramsJSON: paramsJSON) else {
            throw GoatCoreError.environmentOffline(environmentID: trimmedEnv)
        }

        let peer = frames.catalog.fleetPeer(nodeID: trimmedEnv, connectedTransports: connectedSet)
            ?? pairedNodeID.flatMap { frames.catalog.fleetPeer(nodeID: $0, connectedTransports: connectedSet) }
        if let peer,
           peer.isEnabled,
           peer.isOnline,
           peer.transportEnvironmentID != trimmedEnv,
           connectedSet.contains(peer.transportEnvironmentID),
           let hubSocket = lock.withLock({ (!revokedEnvIDs.contains(peer.transportEnvironmentID)) ? socketIDByEnv[peer.transportEnvironmentID] : nil }) {
            let injected = Self.injectRemoteMachineWireIfAbsent(
                paramsJSON: paramsJSON,
                nodeID: peer.nodeID,
                name: peer.label
            )
            return CanonicalRPCRoute(
                transportEnvironmentID: peer.transportEnvironmentID,
                socketID: hubSocket,
                paramsJSON: injected,
                isRelayed: true
            )
        }

        throw GoatCoreError.environmentOffline(environmentID: trimmedEnv)
    }

    private static func injectRemoteMachineWireIfAbsent(
        paramsJSON: String,
        nodeID: String,
        name: String
    ) -> String {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let machineWire: [String: Any] = [
            "nodeId": nodeID,
            "name": trimmedName.isEmpty ? nodeID : trimmedName,
        ]
        let trimmed = paramsJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed == "{}" {
            return LiveGoatCoreClientProjections.encodeJSON(["machine": machineWire])
        }
        guard var obj = LiveGoatCoreClientProjections.parseJSONObject(trimmed) else {
            return paramsJSON
        }
        if obj["machine"] == nil || obj["machine"] is NSNull {
            obj["machine"] = machineWire
            return LiveGoatCoreClientProjections.encodeJSON(obj)
        }
        return paramsJSON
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
        let route = try resolveCanonicalRPCRoute(environmentID: environmentID, method: method, paramsJSON: paramsJSON)
        let transportEnvID = route.transportEnvironmentID
        let socketID = route.socketID
        let effectiveParamsJSON = route.paramsJSON
        if let expectedSocketID, socketID != expectedSocketID {
            throw GoatCoreError.environmentOffline(environmentID: transportEnvID)
        }
        socketGovernor.touchDirectActivity(environmentID: transportEnvID)
        if let flightKey = Self.normalizedSingleFlightKey(
            environmentID: transportEnvID,
            socketID: socketID,
            method: method,
            paramsJSON: effectiveParamsJSON
        ) {
            return try await performSingleFlightReadRPC(
                key: flightKey,
                paramsJSON: effectiveParamsJSON,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs,
                preserveStructuredReason: preserveStructuredReason
            )
        }

        let quotaToken = try frames.rpcSession.beginPendingRequest(
            environmentID: transportEnvID,
            socketID: socketID,
            method: method,
            paramsJSON: effectiveParamsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs
        )
        defer { frames.rpcSession.completePendingRequest(environmentID: transportEnvID, requestID: quotaToken) }

        let requestID = try bridge.sendRpcRequest(
            socketID: socketID,
            environmentID: transportEnvID,
            method: method,
            paramsJSON: effectiveParamsJSON,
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
                        guard socketIDByEnv[transportEnvID] == socketID else {
                            return .immediate(.failure(GoatCoreError.environmentOffline(environmentID: transportEnvID)))
                        }
                        pendingRPCs[requestID] = (environmentID: transportEnvID, continuation: continuation)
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
    func finishSharedFlightLocked(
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

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if isPinned {
            let ownerMachineID = target.remoteMachineNodeID ?? target.transportEnvironmentID
            let firstPinnedKey = frames.pinnedEntriesInOrder(forMachineID: ownerMachineID).first?.pinOrderKey
            params["orderKey"] = Self.pinOrderKeyBetween(before: nil, after: firstPinnedKey)
                ?? Self.pinOrderKeyBetween(before: nil, after: nil)
                ?? "n"
        }
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: isPinned ? "pin_thread" : "unpin_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            fallbackPinned: isPinned,
            fallbackArchived: nil
        )
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteDeleteArchive)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "archived": isArchived,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "archive_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            fallbackPinned: nil,
            fallbackArchived: isArchived
        )
    }
}
