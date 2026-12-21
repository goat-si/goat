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
        let item = TerminalSessionItem(
            sessionID: scopedID,
            environmentID: target.transportEnvironmentID,
            threadID: fullThread,
            cwd: (dict["cwd"] as? String) ?? fallbackCwd ?? ".",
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
