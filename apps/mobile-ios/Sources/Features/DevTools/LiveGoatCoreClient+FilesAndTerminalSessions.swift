import Foundation

/// Terminal host operations, live output streaming, launcher snapshots, and backing thread creation
/// on `LiveGoatCoreClient` (s6b / s6t / P0-10 / P1-14).
extension LiveGoatCoreClient {
    public func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: environmentID.isEmpty ? nil : environmentID,
            scopedOrRawThreadID: nil
        )
        let envID = target.transportEnvironmentID
        _ = try requireAttachedSocket(for: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let scopes = snap.scopes
        let canRead = scopes.map { $0.contains("terminal:read") || $0.contains("terminal:operate") } ?? true
        let canOperate = scopes.map { $0.contains("terminal:operate") } ?? true
        return TerminalAccess(canRead: canRead, canOperate: canOperate, isMac: snap.hostPlatformIsMac)
    }

    private func buildSubscribeTerminalFrame(
        subID: String,
        target: LiveResolvedStoredTerminalTarget,
        resume: Bool
    ) -> [String: Any] {
        let cols = target.existing?.item.dimensions.cols ?? 80
        let rows = target.existing?.item.dimensions.rows ?? 24
        var frame: [String: Any] = [
            "type": "subscribe_terminal",
            "subId": subID,
            "terminalId": target.rawTerminalID,
            "cols": cols,
            "rows": rows,
            "resizeNotifications": true,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            frame["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            frame["machine"] = remoteMachine.wireObject
        }
        // Only send `after` when resuming an existing mounted view after a transport drop
        // (`terminalMethods.ts:390-393`, `output.rs:384-403`). A fresh attach omits `after`
        // so the host replays the scrollback buffer into a newly created terminal surface.
        if resume,
           let cursor = frames.botSettings.terminalOutput.savedCursor(
               environmentID: target.transportEnvironmentID,
               remoteNodeID: target.remoteMachine?.nodeID,
               rawTerminalID: target.rawTerminalID
           ) {
            frame["after"] = [
                "epoch": cursor.epoch,
                "position": cursor.byteOffset,
            ]
        }
        return frame
    }

    private func sendTerminalUnsubscribe(environmentID: String, socketID: String, subID: String) {
        let activeSocket = (try? requireAttachedSocket(for: environmentID)) ?? socketID
        let unsubJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "unsubscribe",
            "subId": subID,
        ])
        try? bridge.sendRawText(socketID: activeSocket, text: unsubJSON)
    }

    private func attachTerminalSubscription<Stream>(
        sessionID: String,
        resume: Bool,
        makeStream: (
            _ subID: String,
            _ target: LiveResolvedStoredTerminalTarget,
            _ onCancel: @escaping @Sendable () -> Void
        ) -> Stream
    ) throws -> Stream {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let envID = target.transportEnvironmentID
        let socketID = try requireAttachedSocket(for: envID)
        let subID = "sub-term-\(UUID().uuidString)"
        let frame = buildSubscribeTerminalFrame(subID: subID, target: target, resume: resume)
        let stream = makeStream(subID, target) { [weak self] in
            self?.sendTerminalUnsubscribe(environmentID: envID, socketID: socketID, subID: subID)
        }
        do {
            try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
        } catch {
            frames.botSettings.terminalOutput.cancelSubscriptionWithoutClearingCursor(subID: subID)
            throw error
        }
        return stream
    }

    public func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        try attachTerminalSubscription(sessionID: sessionID, resume: false) { subID, target, onCancel in
            frames.botSettings.terminalOutput.subscribeData(
                subID: subID,
                environmentID: target.transportEnvironmentID,
                remoteNodeID: target.remoteMachine?.nodeID,
                rawTerminalID: target.rawTerminalID,
                onCancel: onCancel
            )
        }
    }

    func subscribeTerminalEvents(
        sessionID: String,
        resume: Bool = false
    ) async throws -> AsyncThrowingStream<LiveTerminalStreamEvent, any Error> {
        try attachTerminalSubscription(sessionID: sessionID, resume: resume) { subID, target, onCancel in
            frames.botSettings.terminalOutput.subscribeEvents(
                subID: subID,
                environmentID: target.transportEnvironmentID,
                remoteNodeID: target.remoteMachine?.nodeID,
                rawTerminalID: target.rawTerminalID,
                onCancel: onCancel
            )
        }
    }

    private func commitOpenedTerminalSession(
        rawResponse: String?,
        target: LiveTerminalRouteTarget,
        fallbackID: String,
        fallbackCwd: String?,
        fallbackWorktreePath: String? = nil,
        fallbackTitle: String,
        filterByWireThread: Bool
    ) throws -> (stored: LiveStoredTerminalSession, snapshot: TerminalSnapshot) {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawResponse) ?? [:]
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        guard let stored = projectStoredTerminalSession(
            termObj,
            target: target,
            fallbackID: fallbackID,
            fallbackCwd: fallbackCwd,
            fallbackWorktreePath: fallbackWorktreePath,
            fallbackTitle: fallbackTitle
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a terminal summary.")
        }
        frames.botSettings.terminalSessions.upsert(stored)
        rememberTerminalSessions([stored.item])
        notifyTerminalsChanged()
        let sessions = frames.botSettings.terminalSessions.allEntries()
            .filter {
                $0.transportEnvironmentID == target.transportEnvironmentID
                    && $0.remoteMachine?.nodeID == target.remoteMachine?.nodeID
                    && (!filterByWireThread || $0.wireThreadID == target.wireThreadID)
            }
            .map(\.item)
        let snapshot = TerminalSnapshot(
            revision: 1,
            activeSessionID: stored.item.sessionID,
            sessions: sessions.isEmpty ? [stored.item] : sessions
        )
        return (stored, snapshot)
    }

    public func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        let snapshot = try await loadTerminalSnapshot(threadID: threadID)
        let rawRequested = LiveTerminalSessionID.rawTerminalIDValue(from: terminalID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if let matched = snapshot.sessions.first(where: {
            $0.sessionID == terminalID || LiveTerminalSessionID.rawTerminalIDValue(from: $0.sessionID) == rawRequested
        }) {
            return TerminalSnapshot(
                revision: snapshot.revision,
                activeSessionID: matched.sessionID,
                sessions: snapshot.sessions
            )
        }
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: nil,
            scopedOrRawThreadID: threadID
        )
        let effectiveTerminalID = rawRequested.isEmpty ? nextTerminalIDForThread(target: target) : rawRequested
        let location = resolveThreadTerminalOpenLocation(
            for: target,
            requestedTerminalID: effectiveTerminalID,
            explicitCwd: nil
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
        let opened = try commitOpenedTerminalSession(
            rawResponse: raw,
            target: target,
            fallbackID: effectiveTerminalID,
            fallbackCwd: location.cwd,
            fallbackWorktreePath: location.worktreePath,
            fallbackTitle: effectiveTerminalID,
            filterByWireThread: true
        )
        let created = opened.stored.item
        var all = snapshot.sessions
        if !all.contains(where: { $0.sessionID == created.sessionID }) {
            all.append(created)
        }
        return TerminalSnapshot(
            revision: snapshot.revision &+ 1,
            activeSessionID: created.sessionID,
            sessions: all
        )
    }

    public func openTerminal(
        environmentID: String,
        threadID: String?,
        terminalID: String,
        cwd: String?,
        initialInput: String?
    ) async throws -> TerminalSnapshot {
        try await openTerminal(
            environmentID: environmentID,
            threadID: threadID,
            terminalID: terminalID,
            cwd: cwd,
            worktreePath: nil,
            initialInput: initialInput
        )
    }

    func openTerminal(
        environmentID: String,
        threadID: String?,
        terminalID: String,
        cwd: String?,
        worktreePath: String?,
        initialInput: String?
    ) async throws -> TerminalSnapshot {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: environmentID.isEmpty ? nil : environmentID,
            scopedOrRawThreadID: threadID
        )
        let rawRequested = LiveTerminalSessionID.rawTerminalIDValue(from: terminalID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveTerminalID = rawRequested.isEmpty ? nextTerminalIDForThread(target: target) : rawRequested
        let location = resolveThreadTerminalOpenLocation(
            for: target,
            requestedTerminalID: effectiveTerminalID,
            explicitCwd: cwd,
            explicitWorktreePath: worktreePath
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
        let opened = try commitOpenedTerminalSession(
            rawResponse: raw,
            target: target,
            fallbackID: rawRequested,
            fallbackCwd: location.cwd,
            fallbackWorktreePath: location.worktreePath,
            fallbackTitle: "Terminal",
            filterByWireThread: true
        )
        if let initialInput, !initialInput.isEmpty {
            _ = try await sendTerminalInput(sessionID: opened.stored.item.sessionID, input: initialInput)
        }
        return opened.snapshot
    }

    public func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        let clampedCols = max(1, min(1000, cols))
        let clampedRows = max(1, min(500, rows))
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        var frame: [String: Any] = [
            "type": "terminal_resize",
            "terminalId": target.rawTerminalID,
            "cols": clampedCols,
            "rows": clampedRows,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            frame["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            frame["machine"] = remoteMachine.wireObject
        }
        try sendFireAndForgetFrame(
            environmentID: target.transportEnvironmentID,
            frameJSON: LiveGoatCoreClientProjections.encodeJSON(frame)
        )
        if var updated = frames.botSettings.terminalSessions.updateDimensions(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID,
            cols: clampedCols,
            rows: clampedRows
        ) {
            if updated.item.worktreePath == nil,
               let existingWt = target.existing?.item.worktreePath {
                updated.item = TerminalSessionItem(
                    sessionID: updated.item.sessionID,
                    environmentID: updated.item.environmentID,
                    threadID: updated.item.threadID,
                    cwd: updated.item.cwd,
                    worktreePath: existingWt,
                    status: updated.item.status,
                    exitCode: updated.item.exitCode,
                    dimensions: updated.item.dimensions,
                    metadata: updated.item.metadata,
                    reconnectGeneration: updated.item.reconnectGeneration,
                    cursor: updated.item.cursor,
                    outputLines: updated.item.outputLines
                )
                frames.botSettings.terminalSessions.upsert(updated)
            }
            rememberTerminalSessions([updated.item])
            return updated.item
        }
        let existing = target.existing?.item
        let updatedItem = TerminalSessionItem(
            sessionID: existing?.sessionID ?? sessionID,
            environmentID: target.transportEnvironmentID,
            threadID: target.fullThreadID,
            cwd: existing?.cwd ?? ".",
            worktreePath: existing?.worktreePath,
            status: existing?.status ?? .running,
            exitCode: existing?.exitCode,
            dimensions: TerminalDimensions(cols: clampedCols, rows: clampedRows),
            metadata: existing?.metadata ?? TerminalMetadata(title: "Terminal", scrollbackLines: 0),
            reconnectGeneration: existing?.reconnectGeneration ?? 1,
            cursor: existing?.cursor ?? TerminalCursor(),
            outputLines: existing?.outputLines ?? []
        )
        rememberTerminalSessions([updatedItem])
        return updatedItem
    }

    public func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: nil,
            scopedOrRawThreadID: threadID
        )
        let envID = target.transportEnvironmentID
        let workspaceContext = resolveThreadWorkspaceContext(for: target)
        let remoteNodeID = target.remoteMachine?.nodeID
        let meta = frames.threadCardMetadata(
            environmentID: envID,
            rawThreadID: target.wireThreadID,
            remoteMachineNodeID: remoteNodeID
        )
        let resolvedProjectID = workspaceContext.projectID ?? meta?.projectID
        let resolvedScript: LiveProjectScriptRecord? = {
            if let remoteNodeID {
                if let remoteMatch = frames.botSettings.runtimeStore.projectScript(
                    environmentID: remoteNodeID,
                    projectID: resolvedProjectID,
                    scriptID: scriptID
                ) {
                    return remoteMatch
                }
                if let canonicalRemoteEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: remoteNodeID),
                   canonicalRemoteEnv != remoteNodeID {
                    return frames.botSettings.runtimeStore.projectScript(
                        environmentID: canonicalRemoteEnv,
                        projectID: resolvedProjectID,
                        scriptID: scriptID
                    )
                }
                return nil
            }
            return frames.botSettings.runtimeStore.projectScript(
                environmentID: envID,
                projectID: resolvedProjectID,
                scriptID: scriptID
            )
        }()
        guard let script = resolvedScript else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Project script '\(scriptID)' is not configured on this computer."))
        }
        let effectiveTerminalID = nextTerminalIDForThread(target: target)
        // Project scripts always run in the thread's worktree/workspace root (never hijacked
        // by an unrelated custom-folder terminal session opened earlier on the same thread).
        let location = Self.resolveTerminalOpenLocation(
            terminalLocation: nil,
            activeSessionLocation: nil,
            workspaceRoot: workspaceContext.workspaceRoot,
            threadShellWorktreePath: workspaceContext.worktreePath,
            threadDetailWorktreePath: workspaceContext.worktreePath
        )
        let payload = buildTerminalOpenPayload(
            target: target,
            terminalID: effectiveTerminalID,
            location: location,
            shell: ["/bin/sh", "-lc", script.command]
        )
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return try commitOpenedTerminalSession(
            rawResponse: raw,
            target: target,
            fallbackID: effectiveTerminalID,
            fallbackCwd: location.cwd,
            fallbackWorktreePath: location.worktreePath,
            fallbackTitle: script.name,
            filterByWireThread: false
        ).snapshot
    }

    public func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
        let state: (order: [String], records: [String: PersistedPairedMachineRecord], statuses: [String: MachineConnectionStatus], active: String?, connected: Set<String>) = lock.withLock {
            (machineOrder, pairedMachines, connectionStatusByEnv, activeMachineID, Set(socketIDByEnv.keys))
        }
        var pairedNodeIDs = Set<String>()
        var machines: [TerminalLauncherMachineInfo] = state.order.compactMap { envID in
            guard let record = state.records[envID] else { return nil }
            pairedNodeIDs.insert(envID)
            pairedNodeIDs.insert(record.nodeID)
            let status = state.statuses[envID] ?? .offline
            let awake = status == .online || status == .degraded
            let snap = frames.botSettings.snapshot(for: envID)
            let canOperate = snap.scopes.map { $0.contains("terminal:operate") } ?? true
            return TerminalLauncherMachineInfo(
                id: envID,
                nodeId: envID,
                label: frames.hostLabel(for: envID) ?? record.displayName,
                transportEnvironmentId: envID,
                isAwake: awake,
                canOperateTerminal: canOperate
            )
        }

        // P1-14: Include Fleet remote peers relayed through connected paired hosts.
        var seenRemoteKeys = Set<String>()
        for peer in frames.catalog.liveFleetPeers(connectedTransports: state.connected) {
            guard !peer.isHidden, peer.isEnabled, !pairedNodeIDs.contains(peer.nodeID) else { continue }
            let remoteKey = TerminalLauncherLogic.remoteMachineKey(
                environmentId: peer.transportEnvironmentID,
                nodeId: peer.nodeID
            )
            guard seenRemoteKeys.insert(remoteKey).inserted else { continue }
            let transportStatus = state.statuses[peer.transportEnvironmentID] ?? .offline
            let transportAwake = transportStatus == .online || transportStatus == .degraded
            let snap = frames.botSettings.snapshot(for: peer.transportEnvironmentID)
            let canOperate = snap.scopes.map { $0.contains("terminal:operate") } ?? true
            machines.append(
                TerminalLauncherMachineInfo(
                    id: remoteKey,
                    nodeId: peer.nodeID,
                    label: peer.label,
                    transportEnvironmentId: peer.transportEnvironmentID,
                    isAwake: transportAwake && peer.isOnline,
                    canOperateTerminal: canOperate
                )
            )
        }

        let liveThreads = frames.liveThreads()
        let projectsByEnv: [String: [String: String]] = Dictionary(state.order.map { envID in
            let map = Dictionary(frames.catalog.liveProjects(environmentID: envID).compactMap { p -> (String, String)? in
                let root = p.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !root.isEmpty else { return nil }
                return (p.id, root)
            }, uniquingKeysWith: { _, latest in latest })
            return (envID, map)
        }, uniquingKeysWith: { _, latest in latest })

        let threads: [TerminalLauncherThreadInfo] = liveThreads.map { thread in
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            let envID = thread.machineID
            let lifecycle = frames.threadList.lifecycleRecord(forScopedID: thread.id)
            let remoteFromPrefix = Self.parseRemoteThreadID(rawID)
            let fleetFallbackPeer: LiveFleetPeerRecord? = (lifecycle?.remoteMachineNodeID == nil && remoteFromPrefix == nil && state.records[envID] == nil)
                ? frames.catalog.fleetPeer(nodeID: envID, connectedTransports: state.connected)
                : nil
            let remoteNodeID = lifecycle?.remoteMachineNodeID ?? remoteFromPrefix?.nodeID ?? fleetFallbackPeer?.nodeID
            let transportEnvID = lifecycle?.transportEnvironmentID ?? fleetFallbackPeer?.transportEnvironmentID ?? envID
            let canonicalThreadID: String
            if let remoteNodeID {
                let inner = remoteFromPrefix?.rawThreadID ?? lifecycle?.rawThreadID ?? rawID
                canonicalThreadID = "goat2-remote:\(remoteNodeID):\(inner)"
            } else {
                canonicalThreadID = rawID
            }
            let meta = frames.threadCardMetadata(
                environmentID: transportEnvID,
                rawThreadID: rawID,
                remoteMachineNodeID: remoteNodeID ?? (envID != transportEnvID ? envID : nil)
            )
            let projRoot = (thread.projectID.isEmpty ? nil : projectsByEnv[transportEnvID]?[thread.projectID])
                ?? thread.projectWorkspaceRoot
            return TerminalLauncherThreadInfo(
                threadId: canonicalThreadID,
                environmentId: transportEnvID,
                remoteMachineNodeId: remoteNodeID,
                projectId: thread.projectID.isEmpty ? nil : thread.projectID,
                worktreePath: meta?.workspaceRoot,
                projectWorkspaceRoot: projRoot,
                updatedAtMs: Int64(saturating: (thread.updatedAt?.timeIntervalSince1970 ?? 0) * 1000),
                isSideChat: meta?.sideChatOfThreadID != nil
            )
        }

        let primaryID = state.active ?? state.order.first
        let primarySnap = primaryID.map { frames.botSettings.snapshot(for: $0) }
        let executionConfig = TerminalLauncherExecutionConfig(
            primaryEnvironmentId: primaryID,
            localNodeId: primaryID,
            localName: primaryID.flatMap { frames.hostLabel(for: $0) ?? state.records[$0]?.displayName } ?? "",
            hubNodeId: primarySnap?.fleetHomeNodeID,
            fleetKnown: primarySnap?.fleetReceived ?? false,
            defaultExecutionMachineSetting: primarySnap?.defaultExecutionMachineSetting ?? "last",
            settingsKnown: primarySnap?.settingsReceived ?? false,
            settingsReadFailed: primarySnap?.settingsReadIssuePresent ?? false
        )

        var modelOptionsByEnv: [String: [TerminalLauncherModelOption]] = [:]
        for envID in state.order {
            let choices = frames.botSettings.snapshot(for: envID).modelChoices
            modelOptionsByEnv[envID] = choices.enumerated().map { idx, choice in
                TerminalLauncherModelOption(
                    selection: TerminalLauncherModelSelection(
                        instanceId: choice.instanceID,
                        model: choice.model
                    ),
                    isDefault: idx == 0,
                    isUnavailable: false
                )
            }
        }

        var listedTerminals: [String: [String]] = [:]
        for entry in frames.botSettings.terminalSessions.allEntries() {
            let key = TerminalLauncherSnapshot.threadKey(
                environmentId: entry.transportEnvironmentID,
                threadId: entry.fullThreadID
            )
            listedTerminals[key, default: []].append(entry.rawTerminalID)
        }

        return TerminalLauncherSnapshot(
            machines: machines,
            threads: threads,
            executionConfig: executionConfig,
            modelOptionsByEnvironmentId: modelOptionsByEnv,
            listedTerminalIdsByThreadKey: listedTerminals
        )
    }

    public func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: request.environmentId,
            scopedOrRawThreadID: nil
        )
        var payload: [String: Any] = [
            "kind": "user",
            "title": request.title,
            "modelSelection": [
                "instanceId": request.modelSelection.instanceId,
                "model": request.modelSelection.model,
            ],
            "runtimeMode": request.runtimeMode,
            "interactionMode": request.interactionMode,
        ]
        // P0-10: Mirror `packages/client-runtime/src/goat2/commandMethod.ts:327-336` (`resolveProjectTarget`):
        // strip `"goat2-folder:"` into `"cwd"` (omitting `"projectId"`, and omitting `"cwd"` when `"~"`),
        // because Rust `start_thread` rejects synthetic `"goat2-folder:..."` projectIds with `project_not_found`.
        let folderPrefix = "goat2-folder:"
        let trimmedProjectID = request.projectId.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedProjectID.hasPrefix(folderPrefix) {
            let folderCwd = String(trimmedProjectID.dropFirst(folderPrefix.count))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !folderCwd.isEmpty && folderCwd != TerminalLauncherLogic.homeFolder {
                payload["cwd"] = folderCwd
            }
        } else if !trimmedProjectID.isEmpty {
            payload["projectId"] = trimmedProjectID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let trimmedWorktree = request.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedBranch = request.branch?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedWorktree.isEmpty {
            var strategy: [String: Any] = [
                "type": "existing_worktree",
                "worktreePath": trimmedWorktree,
            ]
            if !trimmedBranch.isEmpty { strategy["branch"] = trimmedBranch }
            payload["workspaceStrategy"] = strategy
        } else if !trimmedBranch.isEmpty {
            payload["workspaceStrategy"] = [
                "type": "root",
                "branch": trimmedBranch,
            ]
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let createdID = (root?["threadId"] as? String)
            ?? ((root?["thread"] as? [String: Any])?["threadId"] as? String)
            ?? ((root?["thread"] as? [String: Any])?["id"] as? String),
           !createdID.isEmpty {
            return createdID
        }
        return request.threadId
    }
}
