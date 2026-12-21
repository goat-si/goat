import Foundation

/// Terminal route resolution, Fleet remote peer lookup, and stored session projection
/// on `LiveGoatCoreClient` (`P0-11`, `P0-12`, `P1-14`).
extension LiveGoatCoreClient {
    struct LiveTerminalRouteTarget: Sendable, Equatable {
        let transportEnvironmentID: String
        let wireThreadID: String
        let fullThreadID: String
        let remoteMachine: RemoteMachineWireTarget?
    }

    struct LiveResolvedStoredTerminalTarget: Sendable {
        let transportEnvironmentID: String
        let wireThreadID: String?
        let fullThreadID: String
        let rawTerminalID: String
        let remoteMachine: RemoteMachineWireTarget?
        let existing: LiveStoredTerminalSession?
    }

    struct LiveTerminalLocationLike: Sendable, Equatable {
        let cwd: String
        let worktreePath: String?
    }

    struct LiveTerminalOpenLocation: Sendable, Equatable {
        let cwd: String?
        let worktreePath: String?
    }

    struct LiveTerminalThreadWorkspaceContext: Sendable, Equatable {
        let projectID: String?
        let projectTitle: String?
        let workspaceRoot: String?
        let worktreePath: String?
        let currentBranch: String?
    }

    struct LiveTerminalHeaderContext: Sendable, Equatable {
        let projectTitle: String?
        let branch: String?
        let worktreePath: String?
        let workspaceRoot: String?
    }

    static func nonEmptyTerminalPath(_ value: String?, rejectDotPlaceholder: Bool = false) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty else {
            return nil
        }
        if rejectDotPlaceholder && trimmed == "." {
            return nil
        }
        return trimmed
    }

    static func normalizedTerminalPath(_ path: String) -> String {
        var normalized = path.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "\\", with: "/")
        while normalized.count > 1 && normalized.hasSuffix("/") {
            normalized.removeLast()
        }
        return normalized
    }

    static func terminalPath(_ path: String, isSameOrInside base: String) -> Bool {
        let normPath = normalizedTerminalPath(path)
        let normBase = normalizedTerminalPath(base)
        guard !normPath.isEmpty, !normBase.isEmpty else { return false }
        if normPath == normBase { return true }
        if normBase == "/" { return normPath.hasPrefix("/") }
        return normPath.hasPrefix(normBase + "/")
    }

    /// RN `resolvePreferredThreadWorktreePath` (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:62-67`).
    static func resolvePreferredThreadWorktreePath(
        threadShellWorktreePath: String?,
        threadDetailWorktreePath: String?
    ) -> String? {
        nonEmptyTerminalPath(threadDetailWorktreePath, rejectDotPlaceholder: true)
            ?? nonEmptyTerminalPath(threadShellWorktreePath, rejectDotPlaceholder: true)
    }

    /// RN `resolveTerminalOpenLocation` (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:69-97`),
    /// extended to preserve explicit caller-supplied `cwd` (e.g. `NewTerminalSheet` staged launch)
    /// while still forwarding `worktreePath` when known.
    static func resolveTerminalOpenLocation(
        explicitCwd: String? = nil,
        explicitWorktreePath: String? = nil,
        terminalLocation: LiveTerminalLocationLike?,
        activeSessionLocation: LiveTerminalLocationLike?,
        workspaceRoot: String?,
        threadShellWorktreePath: String?,
        threadDetailWorktreePath: String?
    ) -> LiveTerminalOpenLocation {
        let preferredThreadWorktreePath = resolvePreferredThreadWorktreePath(
            threadShellWorktreePath: threadShellWorktreePath,
            threadDetailWorktreePath: threadDetailWorktreePath
        )
        if let explicit = nonEmptyTerminalPath(explicitCwd) {
            let resolvedWorktree = nonEmptyTerminalPath(explicitWorktreePath, rejectDotPlaceholder: true)
                ?? preferredThreadWorktreePath
            return LiveTerminalOpenLocation(cwd: explicit, worktreePath: resolvedWorktree)
        }
        if let sessionLocation = terminalLocation ?? activeSessionLocation,
           let sessionCwd = nonEmptyTerminalPath(sessionLocation.cwd, rejectDotPlaceholder: true) {
            // Keep cwd paired with its identity; nil identifies the project checkout.
            return LiveTerminalOpenLocation(
                cwd: sessionCwd,
                worktreePath: nonEmptyTerminalPath(sessionLocation.worktreePath, rejectDotPlaceholder: true)
            )
        }
        let fallbackRoot = nonEmptyTerminalPath(workspaceRoot, rejectDotPlaceholder: true)
        return LiveTerminalOpenLocation(
            cwd: preferredThreadWorktreePath ?? fallbackRoot,
            worktreePath: preferredThreadWorktreePath
        )
    }

    /// Resolves cached card / raw-card / catalog / hot-shell workspace context for a thread target
    /// across both direct and Fleet remote relayed cards without blocking on network I/O.
    func resolveThreadWorkspaceContext(
        for target: LiveTerminalRouteTarget
    ) -> LiveTerminalThreadWorkspaceContext {
        let wireThreadID = target.wireThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !wireThreadID.isEmpty else {
            return LiveTerminalThreadWorkspaceContext(
                projectID: nil, projectTitle: nil, workspaceRoot: nil, worktreePath: nil, currentBranch: nil
            )
        }
        let ownerEnv = target.remoteMachine?.nodeID ?? target.transportEnvironmentID
        let canonicalOwnerEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: ownerEnv)
        let scopedOwner = HostScopedThreadID.format(environmentID: ownerEnv, threadID: wireThreadID)
        let scopedCanonicalOwner = canonicalOwnerEnv.map {
            HostScopedThreadID.format(environmentID: $0, threadID: wireThreadID)
        }
        let scopedTransport = HostScopedThreadID.format(environmentID: target.transportEnvironmentID, threadID: wireThreadID)
        var candidateScopedIDs = [scopedOwner]
        if let scopedCanonicalOwner, !candidateScopedIDs.contains(scopedCanonicalOwner) {
            candidateScopedIDs.append(scopedCanonicalOwner)
        }
        if !candidateScopedIDs.contains(scopedTransport) {
            candidateScopedIDs.append(scopedTransport)
        }

        let lookup: (entry: LiveGoatCoreClientFrames.CardEntry?, rawJSON: String?) = frames.lock.withLock {
            var preferredEnvs = [target.transportEnvironmentID]
            if !preferredEnvs.contains(ownerEnv) { preferredEnvs.append(ownerEnv) }
            if let canonicalOwnerEnv, !preferredEnvs.contains(canonicalOwnerEnv) {
                preferredEnvs.append(canonicalOwnerEnv)
            }
            for envKey in preferredEnvs {
                if let envCards = frames.cardsByEnv[envKey] {
                    for scopedKey in candidateScopedIDs {
                        if let entry = envCards[scopedKey] {
                            return (entry, frames.baselineRawCardJSONByEnv[envKey]?[scopedKey])
                        }
                    }
                }
            }
            for (envKey, envCards) in frames.cardsByEnv {
                for scopedKey in candidateScopedIDs {
                    if let entry = envCards[scopedKey] {
                        return (entry, frames.baselineRawCardJSONByEnv[envKey]?[scopedKey])
                    }
                }
            }
            return (nil, nil)
        }

        var rawWorktreePath: String?
        var rawWorkspaceRoot: String?
        var rawBranch: String?
        var rawProjectID: String?
        var hasAuthoritativeRawCard = false

        if let rawJSON = lookup.rawJSON,
           let obj = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) {
            hasAuthoritativeRawCard = true
            let workspaceObj = obj["workspace"] as? [String: Any]
            let checkoutObj = obj["checkout"] as? [String: Any]
            let engineObj = obj["engine"] as? [String: Any]
            rawWorktreePath = Self.nonEmptyTerminalPath(workspaceObj?["worktreePath"] as? String, rejectDotPlaceholder: true)
            rawWorkspaceRoot = Self.nonEmptyTerminalPath(checkoutObj?["mainRoot"] as? String, rejectDotPlaceholder: true)
                ?? Self.nonEmptyTerminalPath(workspaceObj?["root"] as? String, rejectDotPlaceholder: true)
                ?? Self.nonEmptyTerminalPath(obj["effectiveCwd"] as? String, rejectDotPlaceholder: true)
                ?? Self.nonEmptyTerminalPath(engineObj?["cwd"] as? String, rejectDotPlaceholder: true)
            rawBranch = Self.nonEmptyTerminalPath(workspaceObj?["branch"] as? String)
            rawProjectID = Self.nonEmptyTerminalPath(obj["projectId"] as? String)
        }

        let hotShellSummary: ThreadSummary? = lookup.entry == nil
            ? (hydratedHotShellThreads(machineIDFilter: ownerEnv).first {
                $0.id == scopedOwner || HostScopedThreadID.rawThreadID(from: $0.id) == wireThreadID
            } ?? hydratedHotShellThreads(machineIDFilter: target.transportEnvironmentID).first {
                $0.id == scopedTransport || HostScopedThreadID.rawThreadID(from: $0.id) == wireThreadID
            })
            : nil

        let summary = lookup.entry?.summary ?? hotShellSummary
        let meta = lookup.entry?.metadata
        let projectID = meta?.projectID
            ?? rawProjectID
            ?? Self.nonEmptyTerminalPath(summary?.projectID)
        let catalogProject = projectID.flatMap { pid in
            frames.catalog.liveProjects(environmentID: ownerEnv).first(where: { $0.id == pid })
                ?? frames.catalog.liveProjects(environmentID: target.transportEnvironmentID).first(where: { $0.id == pid })
        }

        let catalogProjectRoot = Self.nonEmptyTerminalPath(catalogProject?.workspaceRoot, rejectDotPlaceholder: true)
        let summaryProjectRoot = Self.nonEmptyTerminalPath(summary?.projectWorkspaceRoot, rejectDotPlaceholder: true)
        let metaWorkspaceRoot = Self.nonEmptyTerminalPath(meta?.workspaceRoot, rejectDotPlaceholder: true)
        let resolvedWorkspaceRoot = rawWorkspaceRoot ?? catalogProjectRoot ?? summaryProjectRoot ?? metaWorkspaceRoot

        let resolvedWorktreePath: String?
        if hasAuthoritativeRawCard {
            resolvedWorktreePath = rawWorktreePath
        } else if let metaRoot = metaWorkspaceRoot {
            let baseRoot = catalogProjectRoot ?? summaryProjectRoot
            if let baseRoot {
                resolvedWorktreePath = Self.normalizedTerminalPath(metaRoot) != Self.normalizedTerminalPath(baseRoot)
                    ? metaRoot
                    : nil
            } else {
                // `CardParsing` only leaves `summary.projectWorkspaceRoot == nil` with `meta.workspaceRoot != nil`
                // when `workspace.worktreePath` was set without any project/main checkout root.
                resolvedWorktreePath = metaRoot
            }
        } else {
            resolvedWorktreePath = nil
        }

        let projectTitle = Self.nonEmptyTerminalPath(summary?.projectTitle)
            ?? Self.nonEmptyTerminalPath(catalogProject?.title)
            ?? Self.nonEmptyTerminalPath(summary?.projectName)
        let branch = Self.nonEmptyTerminalPath(meta?.currentBranch) ?? rawBranch

        return LiveTerminalThreadWorkspaceContext(
            projectID: projectID,
            projectTitle: projectTitle,
            workspaceRoot: resolvedWorkspaceRoot,
            worktreePath: resolvedWorktreePath,
            currentBranch: branch
        )
    }

    func resolveThreadTerminalOpenLocation(
        for target: LiveTerminalRouteTarget,
        requestedTerminalID: String?,
        explicitCwd: String?,
        explicitWorktreePath: String? = nil
    ) -> LiveTerminalOpenLocation {
        let context = resolveThreadWorkspaceContext(for: target)
        let threadEntries = frames.botSettings.terminalSessions.allEntries()
            .filter {
                $0.transportEnvironmentID == target.transportEnvironmentID
                    && $0.remoteMachine?.nodeID == target.remoteMachine?.nodeID
                    && $0.wireThreadID == target.wireThreadID
            }
            .sorted { lhs, rhs in
                let lhsDefault = lhs.rawTerminalID == "term-1"
                let rhsDefault = rhs.rawTerminalID == "term-1"
                if lhsDefault != rhsDefault { return lhsDefault }
                return lhs.rawTerminalID.localizedStandardCompare(rhs.rawTerminalID) == .orderedAscending
            }

        func locationLike(from entry: LiveStoredTerminalSession) -> LiveTerminalLocationLike? {
            guard let cwd = Self.nonEmptyTerminalPath(entry.item.cwd, rejectDotPlaceholder: true) else {
                return nil
            }
            let sessionWt: String?
            if let explicitSessionWt = Self.nonEmptyTerminalPath(entry.item.worktreePath, rejectDotPlaceholder: true) {
                sessionWt = explicitSessionWt
            } else if let threadWt = context.worktreePath,
                      Self.terminalPath(cwd, isSameOrInside: threadWt) {
                sessionWt = threadWt
            } else {
                sessionWt = nil
            }
            return LiveTerminalLocationLike(cwd: cwd, worktreePath: sessionWt)
        }

        let rawRequested = requestedTerminalID.map {
            LiveTerminalSessionID.rawTerminalIDValue(from: $0).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let terminalLocation: LiveTerminalLocationLike? = rawRequested.flatMap { reqID in
            guard !reqID.isEmpty else { return nil }
            return threadEntries.first(where: { $0.rawTerminalID == reqID }).flatMap(locationLike(from:))
        }
        let activeSessionLocation: LiveTerminalLocationLike? = threadEntries
            .first(where: { $0.item.status.isInteractive })
            .flatMap(locationLike(from:))

        return Self.resolveTerminalOpenLocation(
            explicitCwd: explicitCwd,
            explicitWorktreePath: explicitWorktreePath,
            terminalLocation: terminalLocation,
            activeSessionLocation: activeSessionLocation,
            workspaceRoot: context.workspaceRoot,
            threadShellWorktreePath: context.worktreePath,
            threadDetailWorktreePath: context.worktreePath
        )
    }

    func nextTerminalIDForThread(target: LiveTerminalRouteTarget) -> String {
        let listed = frames.botSettings.terminalSessions.allEntries()
            .filter {
                $0.transportEnvironmentID == target.transportEnvironmentID
                    && $0.remoteMachine?.nodeID == target.remoteMachine?.nodeID
                    && $0.wireThreadID == target.wireThreadID
            }
            .map(\.rawTerminalID)
        return nextOpenTerminalId(listed: listed, active: nil)
    }

    func buildTerminalOpenPayload(
        target: LiveTerminalRouteTarget,
        terminalID: String,
        location: LiveTerminalOpenLocation,
        cols: Int = 80,
        rows: Int = 24,
        shell: [String]? = nil
    ) -> [String: Any] {
        let rawTerminalID = LiveTerminalSessionID.rawTerminalIDValue(from: terminalID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveTerminalID = rawTerminalID.isEmpty ? nextTerminalIDForThread(target: target) : rawTerminalID
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "terminalId": effectiveTerminalID,
            "cols": cols,
            "rows": rows,
        ]
        if let cwd = Self.nonEmptyTerminalPath(location.cwd) {
            payload["cwd"] = cwd
        }
        if let worktreePath = Self.nonEmptyTerminalPath(location.worktreePath, rejectDotPlaceholder: true) {
            payload["worktreePath"] = worktreePath
        }
        if let shell, !shell.isEmpty {
            payload["shell"] = shell
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        return payload
    }

    func terminalHeaderContext(
        environmentID: String?,
        threadID: String?
    ) -> LiveTerminalHeaderContext? {
        guard let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let target = try? resolveTerminalRouteTarget(
                  explicitEnvironmentID: environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false ? environmentID : nil,
                  scopedOrRawThreadID: threadID
              ) else {
            return nil
        }
        let ctx = resolveThreadWorkspaceContext(for: target)
        return LiveTerminalHeaderContext(
            projectTitle: ctx.projectTitle,
            branch: ctx.currentBranch,
            worktreePath: ctx.worktreePath,
            workspaceRoot: ctx.workspaceRoot
        )
    }

    static func parseRemoteThreadID(_ value: String) -> (nodeID: String, rawThreadID: String)? {
        guard value.hasPrefix("goat2-remote:") else { return nil }
        let rest = value.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let nodeID = rawNode.removingPercentEncoding ?? rawNode
        let inner = String(rest[rest.index(after: colon)...])
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
    }

    func resolveRemotePeerName(nodeID: String, connectedTransports: Set<String>) -> String {
        if let peer = frames.catalog.fleetPeer(nodeID: nodeID, connectedTransports: connectedTransports),
           !peer.label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return peer.label
        }
        if let directName = lock.withLock({ pairedMachines[nodeID]?.displayName }),
           !directName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return directName
        }
        if let pairedName = lock.withLock({ pairedMachines.values.first(where: { $0.nodeID == nodeID })?.displayName }),
           !pairedName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return pairedName
        }
        return nodeID
    }

    func resolveTerminalRouteTarget(
        explicitEnvironmentID: String?,
        scopedOrRawThreadID: String?
    ) throws -> LiveTerminalRouteTarget {
        let connected = Set(connectedEnvironmentIDs())
        let trimmedExplicit = explicitEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedThread = scopedOrRawThreadID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        // 1. Extract optional `HostScopedThreadID` (`"<env>::<thread>"`) and optional fleet remote key.
        let parsedScoped = trimmedThread.isEmpty ? nil : HostScopedThreadID.parse(trimmedThread)
        var candidateEnv = !trimmedExplicit.isEmpty ? trimmedExplicit : (parsedScoped?.environmentID ?? "")
        var rawThread = parsedScoped?.threadID ?? trimmedThread
        var explicitRemoteNodeID: String?

        if let remoteKey = TerminalLauncherLogic.parseRemoteMachineKey(candidateEnv) {
            candidateEnv = remoteKey.environmentId
            explicitRemoteNodeID = remoteKey.nodeId
        }

        // 2. Check lifecycle record first for authoritative remote relay routing (`transportEnvironmentID` + `remoteMachineNodeID`).
        if !trimmedThread.isEmpty {
            let scopedLookup = parsedScoped != nil
                ? trimmedThread
                : (!candidateEnv.isEmpty ? HostScopedThreadID.format(environmentID: candidateEnv, threadID: rawThread) : trimmedThread)
            if let rec = frames.threadList.lifecycleRecord(forScopedID: scopedLookup)
                ?? frames.threadList.lifecycleRecord(forScopedID: trimmedThread),
               let remoteNode = rec.remoteMachineNodeID {
                let name = rec.remoteMachineName ?? resolveRemotePeerName(nodeID: remoteNode, connectedTransports: connected)
                let innerThread = Self.parseRemoteThreadID(rec.rawThreadID)?.rawThreadID ?? rec.rawThreadID
                return LiveTerminalRouteTarget(
                    transportEnvironmentID: rec.transportEnvironmentID,
                    wireThreadID: innerThread,
                    fullThreadID: "goat2-remote:\(remoteNode):\(innerThread)",
                    remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
                )
            }
        }

        // 3. Check explicit `"goat2-remote:<node>:<raw>"` thread prefix.
        if let remote = Self.parseRemoteThreadID(rawThread) {
            let transportEnv: String
            if !candidateEnv.isEmpty, lock.withLock({ pairedMachines[candidateEnv] != nil }) {
                transportEnv = candidateEnv
            } else if let peer = frames.catalog.fleetPeer(nodeID: remote.nodeID, connectedTransports: connected) {
                transportEnv = peer.transportEnvironmentID
            } else {
                transportEnv = try resolveEnvironmentID(explicit: candidateEnv.isEmpty ? nil : candidateEnv)
            }
            let name = resolveRemotePeerName(nodeID: remote.nodeID, connectedTransports: connected)
            return LiveTerminalRouteTarget(
                transportEnvironmentID: transportEnv,
                wireThreadID: remote.rawThreadID,
                fullThreadID: "goat2-remote:\(remote.nodeID):\(remote.rawThreadID)",
                remoteMachine: RemoteMachineWireTarget(nodeID: remote.nodeID, name: name)
            )
        }

        // 4. Explicit remote key (`goat2-fleet-remote:<transport>:<node>`) or unpaired Fleet peer `nodeID`.
        if let remoteNode = explicitRemoteNodeID {
            let transportEnv = try resolveEnvironmentID(explicit: candidateEnv.isEmpty ? nil : candidateEnv)
            let name = resolveRemotePeerName(nodeID: remoteNode, connectedTransports: connected)
            let fullID = rawThread.isEmpty ? "" : "goat2-remote:\(remoteNode):\(rawThread)"
            return LiveTerminalRouteTarget(
                transportEnvironmentID: transportEnv,
                wireThreadID: rawThread,
                fullThreadID: fullID,
                remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
            )
        }

        if !candidateEnv.isEmpty,
           lock.withLock({ pairedMachines[candidateEnv] == nil }),
           let peer = frames.catalog.fleetPeer(nodeID: candidateEnv, connectedTransports: connected) {
            let fullID = rawThread.isEmpty ? "" : "goat2-remote:\(peer.nodeID):\(rawThread)"
            return LiveTerminalRouteTarget(
                transportEnvironmentID: peer.transportEnvironmentID,
                wireThreadID: rawThread,
                fullThreadID: fullID,
                remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label)
            )
        }

        let transportEnv = try resolveEnvironmentID(explicit: candidateEnv.isEmpty ? nil : candidateEnv)
        if rawThread.isEmpty, !trimmedThread.isEmpty {
            rawThread = HostScopedThreadID.rawThreadID(from: trimmedThread)
        }
        return LiveTerminalRouteTarget(
            transportEnvironmentID: transportEnv,
            wireThreadID: rawThread,
            fullThreadID: rawThread,
            remoteMachine: nil
        )
    }

    func resolveStoredTerminalTarget(sessionID: String) throws -> LiveResolvedStoredTerminalTarget {
        let preferredEnv = lock.withLock { activeMachineID }
        if let stored = frames.botSettings.terminalSessions.lookup(
            sessionID: sessionID,
            preferredEnvironmentID: preferredEnv
        ) {
            return LiveResolvedStoredTerminalTarget(
                transportEnvironmentID: stored.transportEnvironmentID,
                wireThreadID: stored.wireThreadID.isEmpty ? nil : stored.wireThreadID,
                fullThreadID: stored.fullThreadID,
                rawTerminalID: stored.rawTerminalID,
                remoteMachine: stored.remoteMachine,
                existing: stored
            )
        }
        if let decoded = LiveTerminalSessionID.decode(sessionID) {
            let connected = Set(connectedEnvironmentIDs())
            let remoteMachine: RemoteMachineWireTarget? = decoded.remoteNodeID.map { nodeID in
                RemoteMachineWireTarget(
                    nodeID: nodeID,
                    name: resolveRemotePeerName(nodeID: nodeID, connectedTransports: connected)
                )
            }
            return LiveResolvedStoredTerminalTarget(
                transportEnvironmentID: decoded.environmentID,
                wireThreadID: nil,
                fullThreadID: "",
                rawTerminalID: decoded.rawTerminalID,
                remoteMachine: remoteMachine,
                existing: nil
            )
        }
        let legacy = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: legacy?.environmentID)
        let rawTid = legacy.map { HostScopedThreadID.rawThreadID(from: $0.threadID) }
        return LiveResolvedStoredTerminalTarget(
            transportEnvironmentID: envID,
            wireThreadID: (rawTid?.isEmpty == false) ? rawTid : nil,
            fullThreadID: legacy?.threadID ?? "",
            rawTerminalID: LiveTerminalSessionID.rawTerminalIDValue(from: sessionID),
            remoteMachine: nil,
            existing: nil
        )
    }

    func shouldUseScopedTerminalSessionID(
        transportEnvironmentID: String,
        remoteMachine: RemoteMachineWireTarget?,
        rawTerminalID: String
    ) -> Bool {
        if remoteMachine != nil { return true }
        let pairedCount = lock.withLock { pairedMachines.count }
        if pairedCount > 1 { return true }
        return frames.botSettings.terminalSessions.allEntries().contains {
            $0.rawTerminalID == rawTerminalID
                && ($0.transportEnvironmentID != transportEnvironmentID || $0.remoteMachine != nil)
        }
    }

    func projectStoredTerminalSession(
        _ dict: [String: Any],
        target: LiveTerminalRouteTarget,
        fallbackID: String? = nil,
        fallbackCwd: String? = nil,
        fallbackWorktreePath: String? = nil,
        fallbackTitle: String? = nil,
        reconnectGeneration: UInt64 = 1
    ) -> LiveStoredTerminalSession? {
        let nonEmptyString: (Any?) -> String? = { raw in
            guard let text = raw as? String else { return nil }
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        let candidateRawID = nonEmptyString(dict["terminalId"])
            ?? nonEmptyString(dict["id"])
            ?? nonEmptyString(fallbackID)
        guard let candidateRawID else { return nil }
        let rawID = LiveTerminalSessionID.rawTerminalIDValue(from: candidateRawID)
        let statusRaw = (dict["status"] as? String)?.lowercased()
        let status: TerminalStatus
        if statusRaw == "error" {
            status = .error
        } else if let live = dict["live"] as? Bool {
            if !live {
                status = .exited
            } else if let statusRaw, let parsed = TerminalStatus(rawValue: statusRaw) {
                status = parsed
            } else {
                status = .running
            }
        } else if let statusRaw, let parsed = TerminalStatus(rawValue: statusRaw) {
            status = parsed
        } else {
            status = .running
        }
        let wireThread = (dict["threadId"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? target.wireThreadID
        let fullThread: String
        if let remote = target.remoteMachine {
            let inner = Self.parseRemoteThreadID(wireThread)?.rawThreadID ?? wireThread
            fullThread = inner.isEmpty ? target.fullThreadID : "goat2-remote:\(remote.nodeID):\(inner)"
        } else {
            fullThread = wireThread
        }
        let scopedID = shouldUseScopedTerminalSessionID(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteMachine: target.remoteMachine,
            rawTerminalID: rawID
        )
            ? LiveTerminalSessionID.encode(
                environmentID: target.transportEnvironmentID,
                remoteNodeID: target.remoteMachine?.nodeID,
                rawTerminalID: rawID
            )
            : rawID
        let resolvedCwd = nonEmptyString(dict["cwd"]) ?? nonEmptyString(fallbackCwd) ?? "."
        let existingEntry = frames.botSettings.terminalSessions.lookupByWire(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: rawID
        )
        let existingMatchingWorktree: String? = {
            guard let existingWt = Self.nonEmptyTerminalPath(existingEntry?.item.worktreePath, rejectDotPlaceholder: true),
                  let existingCwd = Self.nonEmptyTerminalPath(existingEntry?.item.cwd, rejectDotPlaceholder: true),
                  Self.normalizedTerminalPath(existingCwd) == Self.normalizedTerminalPath(resolvedCwd) else {
                return nil
            }
            return existingWt
        }()
        let explicitWorktree = Self.nonEmptyTerminalPath(nonEmptyString(dict["worktreePath"]), rejectDotPlaceholder: true)
            ?? Self.nonEmptyTerminalPath(fallbackWorktreePath, rejectDotPlaceholder: true)
            ?? existingMatchingWorktree
        let resolvedWorktreePath: String? = {
            if let explicitWorktree { return explicitWorktree }
            guard let cleanCwd = Self.nonEmptyTerminalPath(resolvedCwd, rejectDotPlaceholder: true) else {
                return nil
            }
            let effectiveTarget = LiveTerminalRouteTarget(
                transportEnvironmentID: target.transportEnvironmentID,
                wireThreadID: Self.parseRemoteThreadID(wireThread)?.rawThreadID ?? wireThread,
                fullThreadID: fullThread,
                remoteMachine: target.remoteMachine
            )
            let ctx = resolveThreadWorkspaceContext(for: effectiveTarget)
            if let threadWt = ctx.worktreePath, Self.terminalPath(cleanCwd, isSameOrInside: threadWt) {
                return threadWt
            }
            return nil
        }()
        let item = TerminalSessionItem(
            sessionID: scopedID,
            environmentID: target.transportEnvironmentID,
            threadID: fullThread,
            cwd: resolvedCwd,
            worktreePath: resolvedWorktreePath,
            status: status,
            exitCode: dict["exitCode"] as? Int,
            dimensions: TerminalDimensions(
                cols: (dict["cols"] as? Int) ?? 80,
                rows: (dict["rows"] as? Int) ?? 24
            ),
            metadata: TerminalMetadata(
                title: (dict["title"] as? String) ?? fallbackTitle ?? "Terminal",
                scrollbackLines: (dict["scrollbackLines"] as? Int) ?? 0
            ),
            reconnectGeneration: reconnectGeneration
        )
        return LiveStoredTerminalSession(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteMachine: target.remoteMachine,
            wireThreadID: Self.parseRemoteThreadID(wireThread)?.rawThreadID ?? wireThread,
            fullThreadID: fullThread,
            rawTerminalID: rawID,
            item: item
        )
    }

    /// Returns true only when the transport environment (and any remote fleet peer) backing `sessionID`
    /// currently has an active connected socket (and online fleet state, if remote).
    func isTerminalEnvironmentOnline(sessionID: String) -> Bool {
        guard let target = try? resolveStoredTerminalTarget(sessionID: sessionID) else {
            return false
        }
        let envID = target.transportEnvironmentID
        let transportOnline = lock.withLock {
            pairedMachines[envID] != nil && socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID)
        }
        guard transportOnline else { return false }
        if let remoteNodeID = target.remoteMachine?.nodeID {
            let connectedTransports = Set(connectedEnvironmentIDs())
            if let peer = frames.catalog.fleetPeer(nodeID: remoteNodeID, connectedTransports: connectedTransports) {
                return peer.isOnline
            }
        }
        return true
    }

    static func resolveLiveClient(
        from client: any GoatCoreClientProtocol
    ) async -> LiveGoatCoreClient? {
        if let live = client as? LiveGoatCoreClient {
            return live
        }
        if let gated = client as? CutoverGatedGoatCoreClient {
            return try? await gated.gated("subscribeTerminalEvents") { underlying in
                if let live = underlying as? LiveGoatCoreClient { return live }
                if let deferred = underlying as? DeferredLiveGoatCoreClient {
                    return (deferred.resolvedClientIfReady() ?? deferred.resolveForPenPairing()) as? LiveGoatCoreClient
                }
                return nil
            }
        }
        if let deferred = client as? DeferredLiveGoatCoreClient {
            return (deferred.resolvedClientIfReady() ?? deferred.resolveForPenPairing()) as? LiveGoatCoreClient
        }
        return nil
    }
}
