import Foundation

/// Terminal session RPC implementations for `LiveGoatCoreClient` (decomposed from
/// `LiveGoatCoreClientDevSurfaces.swift` to keep every Swift file strictly < 800 lines).
extension LiveGoatCoreClient {
    // MARK: - Terminal

    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        if let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let target = try resolveTerminalRouteTarget(
                explicitEnvironmentID: nil,
                scopedOrRawThreadID: threadID
            )
            var payload: [String: Any] = ["threadId": target.wireThreadID]
            if let remoteMachine = target.remoteMachine {
                payload["machine"] = remoteMachine.wireObject
            }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            let ticket = frames.botSettings.terminalSessions.beginList()
            let raw = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "terminal_list",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
            let rawSessions = (root?["terminals"] as? [[String: Any]]) ?? (root?["sessions"] as? [[String: Any]]) ?? []
            let stored = frames.botSettings.terminalSessions.reconcile(
                transportEnvironmentID: target.transportEnvironmentID,
                remoteNodeID: target.remoteMachine?.nodeID,
                wireThreadID: target.wireThreadID,
                entries: rawSessions.compactMap { projectStoredTerminalSession($0, target: target) },
                ticket: ticket
            )
            let sessions = stored.map(\.item)
            reconcileTerminalSessions(
                environmentID: target.transportEnvironmentID,
                rawThreadID: target.fullThreadID,
                sessions: sessions
            )
            return TerminalSnapshot(
                revision: LiveGoatCoreClientProjections.uint64Value(root?["revision"]) ?? 1,
                activeSessionID: sessions.first?.sessionID,
                sessions: sessions
            )
        }

        // Global roster (Threads tab `Terminals` chip & list): strictly bounded + single-flight + cooldown
        // so connecting 19+ machines never floods `rpc_pending_requests` with hundreds of `terminal_list` RPCs.
        let connectedEnvs = connectedEnvironmentIDs()
        guard !connectedEnvs.isEmpty else {
            let pairedSet = lock.withLock { Set(pairedMachines.keys) }
            let cached = frames.botSettings.terminalSessions.allItems()
                .filter { pairedSet.contains($0.environmentID) }
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }

        let now = Date()
        let shouldScan: Bool = lock.withLock {
            if terminalRosterScanInFlight { return false }
            if let last = terminalRosterLastScanAt, now.timeIntervalSince(last) < 15.0 {
                return false
            }
            terminalRosterScanInFlight = true
            return true
        }
        guard shouldScan else {
            let connectedSet = Set(connectedEnvs)
            let cached = frames.botSettings.terminalSessions.allItems()
                .filter { connectedSet.contains($0.environmentID) }
                .sorted { lhs, rhs in
                    if lhs.environmentID != rhs.environmentID { return lhs.environmentID < rhs.environmentID }
                    return lhs.sessionID < rhs.sessionID
                }
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }
        defer {
            lock.withLock { terminalRosterScanInFlight = false }
        }

        var targets: [LiveTerminalRouteTarget] = []
        var seenTargets = Set<String>()
        let maxTotalTargets = 24
        let storedEntries = frames.botSettings.terminalSessions.allEntries()
        for entry in storedEntries where connectedEnvs.contains(entry.transportEnvironmentID) {
            guard targets.count < maxTotalTargets else { break }
            guard !entry.wireThreadID.isEmpty else { continue }
            let key = "\(entry.transportEnvironmentID)::\(entry.remoteMachine?.nodeID ?? "")::\(entry.wireThreadID)"
            if seenTargets.insert(key).inserted {
                targets.append(LiveTerminalRouteTarget(
                    transportEnvironmentID: entry.transportEnvironmentID,
                    wireThreadID: entry.wireThreadID,
                    fullThreadID: entry.fullThreadID,
                    remoteMachine: entry.remoteMachine
                ))
            }
        }
        let activeEnv = lock.withLock { activeMachineID }
        let orderedEnvs: [String] = if let activeEnv, connectedEnvs.contains(activeEnv) {
            [activeEnv] + connectedEnvs.filter { $0 != activeEnv }
        } else {
            connectedEnvs
        }
        for envID in orderedEnvs {
            guard targets.count < maxTotalTargets else { break }
            let capForEnv = (envID == activeEnv) ? 12 : 3
            var countForEnv = 0
            let liveEnvThreads = frames.liveThreads(environmentID: envID)
            let candidateSource = liveEnvThreads.isEmpty ? hydratedHotShellThreads(machineIDFilter: envID) : liveEnvThreads
            let envThreads = candidateSource
                .filter { !$0.isArchived && $0.machineID == envID }
                .sorted { lhs, rhs in
                    let lLive = lhs.runState == .running || lhs.status == .working || lhs.status == .approval || lhs.status == .input
                    let rLive = rhs.runState == .running || rhs.status == .working || rhs.status == .approval || rhs.status == .input
                    if lLive != rLive { return lLive }
                    if lhs.isPinned != rhs.isPinned { return lhs.isPinned }
                    return (lhs.lastPromptAt ?? lhs.updatedAt ?? .distantPast) > (rhs.lastPromptAt ?? rhs.updatedAt ?? .distantPast)
                }
            for thread in envThreads {
                guard countForEnv < capForEnv, targets.count < maxTotalTargets else { break }
                guard let resolved = try? resolveTerminalRouteTarget(
                    explicitEnvironmentID: envID,
                    scopedOrRawThreadID: thread.id
                ), !resolved.wireThreadID.isEmpty else { continue }
                let key = "\(resolved.transportEnvironmentID)::\(resolved.remoteMachine?.nodeID ?? "")::\(resolved.wireThreadID)"
                if seenTargets.insert(key).inserted {
                    targets.append(resolved)
                    countForEnv += 1
                }
            }
        }

        // Cold/warm-start before live cards arrive: request a single follow-up scan once `cards_caught_up`
        // delivers live threads, and do NOT arm the 15s cooldown on an empty target set.
        if targets.isEmpty {
            lock.withLock { terminalRosterNeedsScanOnFirstCards = true }
            let connectedSet = Set(connectedEnvs)
            let cached = frames.botSettings.terminalSessions.allItems()
                .filter { connectedSet.contains($0.environmentID) }
                .sorted { lhs, rhs in
                    if lhs.environmentID != rhs.environmentID { return lhs.environmentID < rhs.environmentID }
                    return lhs.sessionID < rhs.sessionID
                }
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }

        let maxConcurrentRPCs = 3
        var completedResponses = 0
        await withTaskGroup(
            of: (LiveTerminalRouteTarget, [LiveStoredTerminalSession]?, LiveTerminalSessionStore.ListTicket).self
        ) { group in
            var nextIndex = 0
            func enqueueNext() {
                guard nextIndex < targets.count else { return }
                let target = targets[nextIndex]
                nextIndex += 1
                group.addTask {
                    var payload: [String: Any] = ["threadId": target.wireThreadID]
                    if let remoteMachine = target.remoteMachine {
                        payload["machine"] = remoteMachine.wireObject
                    }
                    let params = LiveGoatCoreClientProjections.encodeJSON(payload)
                    let ticket = self.frames.botSettings.terminalSessions.beginList()
                    guard let raw = try? await self.performCanonicalRPC(
                        environmentID: target.transportEnvironmentID,
                        method: "terminal_list",
                        paramsJSON: params,
                        clientRequestID: UUID().uuidString,
                        timeoutMs: 3_000
                    ) else {
                        return (target, nil, ticket)
                    }
                    let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
                    let rawSessions = (root?["terminals"] as? [[String: Any]]) ?? (root?["sessions"] as? [[String: Any]]) ?? []
                    let projected = rawSessions.compactMap {
                        self.projectStoredTerminalSession($0, target: target)
                    }
                    return (target, projected, ticket)
                }
            }
            for _ in 0..<min(maxConcurrentRPCs, targets.count) {
                enqueueNext()
            }
            for await (target, listed, ticket) in group {
                if let listed {
                    completedResponses += 1
                    let projected = frames.botSettings.terminalSessions.reconcile(
                        transportEnvironmentID: target.transportEnvironmentID,
                        remoteNodeID: target.remoteMachine?.nodeID,
                        wireThreadID: target.wireThreadID,
                        entries: listed,
                        ticket: ticket
                    )
                    reconcileTerminalSessions(
                        environmentID: target.transportEnvironmentID,
                        rawThreadID: target.fullThreadID,
                        sessions: projected.map(\.item)
                    )
                }
                enqueueNext()
            }
        }

        // Arm the 15s cooldown ONLY after the scan completes without cancellation (or with at least one
        // completed response), so SwiftUI `.task(id:)` cancellation during a 20-host burst never locks out scans.
        if !Task.isCancelled && completedResponses > 0 {
            lock.withLock {
                terminalRosterLastScanAt = Date()
                terminalRosterNeedsScanOnFirstCards = false
            }
        }

        let connectedSet = Set(connectedEnvs)
        let merged = frames.botSettings.terminalSessions.allItems()
            .filter { connectedSet.contains($0.environmentID) }
            .sorted { lhs, rhs in
                if lhs.environmentID != rhs.environmentID { return lhs.environmentID < rhs.environmentID }
                return lhs.sessionID < rhs.sessionID
            }
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: merged.first?.sessionID,
            sessions: merged
        )
    }

    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let envID = target.transportEnvironmentID
        let socketID = try requireAttachedSocket(for: envID)
        var paramsObj: [String: Any] = [
            "terminalId": target.rawTerminalID,
            "cols": target.existing?.item.dimensions.cols ?? 80,
            "rows": target.existing?.item.dimensions.rows ?? 24,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            paramsObj["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            paramsObj["machine"] = remoteMachine.wireObject
        }
        try? bridge.subscribeTopic(
            socketID: socketID,
            environmentID: envID,
            topic: "subscribe_terminal",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(paramsObj),
            cursor: nil
        )
        let sessions = frames.botSettings.terminalSessions.allItems()
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: target.existing?.item.sessionID ?? sessionID,
            sessions: sessions.isEmpty ? allCachedTerminalSessions() : sessions
        )
    }

    public func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: nil,
            scopedOrRawThreadID: threadID
        )
        let effectiveTerminalID = nextTerminalIDForThread(target: target)
        let location = resolveThreadTerminalOpenLocation(
            for: target,
            requestedTerminalID: nil,
            explicitCwd: cwd
        )
        let payload = buildTerminalOpenPayload(
            target: target,
            terminalID: effectiveTerminalID,
            location: location
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let obj = (root["terminal"] as? [String: Any]) ?? root
        guard let stored = projectStoredTerminalSession(
            obj,
            target: target,
            fallbackID: effectiveTerminalID,
            fallbackCwd: location.cwd,
            fallbackWorktreePath: location.worktreePath,
            fallbackTitle: title ?? "Terminal"
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a terminal summary.")
        }
        frames.botSettings.terminalSessions.upsert(stored)
        rememberTerminalSessions([stored.item])
        notifyTerminalsChanged()
        return stored.item
    }

    /// Fire-and-forget per `client_frame_forge_search.rs:701` (`terminal_input` has no `reqId`/response).
    /// Splits large pastes into bounded `<= 65,536` UTF-16 code unit frames (`limits.rs:251`, P2-8).
    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let chunks = LiveTerminalSessionID.splitInputUTF16(input)
        for chunk in chunks {
            var frameObj: [String: Any] = [
                "type": "terminal_input",
                "terminalId": target.rawTerminalID,
                "data": chunk,
            ]
            if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
                frameObj["threadId"] = wireThreadID
            }
            if let remoteMachine = target.remoteMachine {
                frameObj["machine"] = remoteMachine.wireObject
            }
            try sendFireAndForgetFrame(
                environmentID: target.transportEnvironmentID,
                frameJSON: LiveGoatCoreClientProjections.encodeJSON(frameObj)
            )
        }
        return target.existing?.item ?? TerminalSessionItem(
            sessionID: sessionID,
            environmentID: target.transportEnvironmentID,
            threadID: target.fullThreadID,
            cwd: ".",
            status: .running,
            metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0)
        )
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        var payload: [String: Any] = ["terminalId": target.rawTerminalID]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_clear",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return target.existing?.item ?? TerminalSessionItem(
            sessionID: sessionID,
            environmentID: target.transportEnvironmentID,
            threadID: target.fullThreadID,
            cwd: ".",
            status: .running,
            metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0)
        )
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let existingItem = target.existing?.item
        var payload: [String: Any] = [
            "terminalId": target.rawTerminalID,
            "cols": existingItem?.dimensions.cols ?? 80,
            "rows": existingItem?.dimensions.rows ?? 24,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_restart",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        // P0-14: `herdr-core` never reuses a terminal ID; `terminal_restart` returns a brand new
        // `CommandValue.terminal` (`client_frame_threads_git.rs:502-506`, `terminalMethods.ts:731-759`).
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        let routeTarget = LiveTerminalRouteTarget(
            transportEnvironmentID: target.transportEnvironmentID,
            wireThreadID: target.wireThreadID ?? "",
            fullThreadID: target.fullThreadID,
            remoteMachine: target.remoteMachine
        )
        let nextGen = (existingItem?.reconnectGeneration ?? 1) &+ 1
        guard let restartedStored = projectStoredTerminalSession(
            termObj,
            target: routeTarget,
            fallbackID: nil,
            fallbackCwd: existingItem?.cwd,
            fallbackWorktreePath: existingItem?.worktreePath,
            fallbackTitle: existingItem?.metadata.title,
            reconnectGeneration: nextGen
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a restarted terminal summary.")
        }

        // Forget cursors for both the old and newly-created terminal IDs.
        frames.botSettings.terminalOutput.forgetCursor(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID
        )
        frames.botSettings.terminalOutput.forgetCursor(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: restartedStored.rawTerminalID
        )

        if let oldStored = target.existing {
            frames.botSettings.terminalSessions.replace(
                oldCompositeKey: oldStored.compositeKey,
                with: restartedStored
            )
            removeCachedTerminalSession(id: oldStored.item.sessionID)
        } else {
            frames.botSettings.terminalSessions.upsert(restartedStored)
            removeCachedTerminalSession(id: sessionID)
        }
        rememberTerminalSessions([restartedStored.item])
        notifyTerminalsChanged()
        return restartedStored.item
    }

    /// Asks the hub that refused, because another hub can reach the same computer and names its terminals differently.
    private func hubListsNoMore(_ target: LiveResolvedStoredTerminalTarget) async -> Bool {
        guard let machine = target.remoteMachine, let thread = target.wireThreadID, !thread.isEmpty,
              let raw = try? await performCanonicalRPC(
                  environmentID: target.transportEnvironmentID,
                  method: "terminal_list",
                  paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["threadId": thread, "machine": machine.wireObject]),
                  clientRequestID: UUID().uuidString
              ),
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let rows = (root["terminals"] as? [[String: Any]]) ?? (root["sessions"] as? [[String: Any]]) else { return false }
        return !rows.contains { row in
            ((row["terminalId"] ?? row["id"]) as? String).map(LiveTerminalSessionID.rawTerminalIDValue(from:)) == target.rawTerminalID
        }
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        var payload: [String: Any] = ["terminalId": target.rawTerminalID]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        do {
            _ = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "terminal_close",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        } catch {
            // A hub refuses to close a terminal that is already gone, which the person asked for anyway.
            guard await hubListsNoMore(target) else { throw error }
        }
        let oldKey = target.existing?.compositeKey ?? LiveTerminalSessionID.compositeKey(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID
        )
        frames.botSettings.terminalSessions.close(compositeKey: oldKey)
        frames.botSettings.terminalOutput.forgetCursor(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID
        )
        removeCachedTerminalSession(id: target.existing?.item.sessionID ?? sessionID)
        notifyTerminalsChanged()
        let remaining = frames.botSettings.terminalSessions.allItems()
        return TerminalSnapshot(revision: 1, activeSessionID: remaining.first?.sessionID, sessions: remaining)
    }
}
