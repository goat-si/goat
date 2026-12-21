import Foundation

/// Extracted metadata from `read_page` log lines (`thread.created`, `thread.changed`,
/// `provider.switched`, `run.accepted`) used to hydrate remote subthreads that lack a cached
/// `ThreadCard` so headers and composers never fall back to `"Thread"` + Hub name + `"Pi default"`.
struct LiveThreadLogMetadata: Sendable, Equatable {
    let title: String?
    let projectID: String?
    let workspaceRoot: String?
    let sideChatOfThreadID: String?
    let parentThreadID: String?
    let lineageParentThreadID: String?
    let lineageRelationship: String?
    let providerID: String?
    let isArchived: Bool?
}

extension LiveGoatCoreClient {
    static let remoteProviderHydrationTimeoutMs: UInt64 = 5_000

    func fetchThreadSummary(
        environmentID: String,
        rawThreadID: String,
        fallbackPinned: Bool?,
        fallbackArchived: Bool?,
        remoteMachineName: String? = nil,
        parsedPageLines: [[String: Any]]? = nil
    ) async throws -> ThreadSummary {
        let parsedRemote = Self.parseRemoteThreadPrefix(rawThreadID)
        let pureRawID = parsedRemote?.rawThreadID ?? rawThreadID
        let rawEnv = parsedRemote?.nodeID ?? environmentID
        let logicalEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: rawEnv) ?? rawEnv
        let scoped = HostScopedThreadID.format(environmentID: logicalEnv, threadID: pureRawID)
        // Search deduped live threads across transports so relayed remote peer cards resolve cleanly.
        if let live = frames.liveThreads().first(where: {
            $0.id == scoped || ($0.machineID == logicalEnv && HostScopedThreadID.rawThreadID(from: $0.id) == pureRawID)
        }) {
            return live.copying(isPinned: fallbackPinned ?? live.isPinned, isArchived: fallbackArchived ?? live.isArchived)
        }
        let cards = (try? bridge.queryShellCards(environmentID: logicalEnv, limit: 200)) ?? []
        if let card = cards.first(where: { $0.threadID == pureRawID }) {
            let base = LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            return base.copying(isPinned: fallbackPinned ?? base.isPinned, isArchived: fallbackArchived ?? base.isArchived)
        }
        let logMeta = parsedPageLines.flatMap { Self.extractThreadLogMetadata(from: $0) }
        let resolvedMachineName = (remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines))
            .flatMap { $0.isEmpty ? nil : $0 } ?? machineDisplayName(for: logicalEnv)
        let projectTitle = logMeta?.projectID.flatMap { pid in
            frames.catalog.liveProjects(environmentID: logicalEnv).first(where: { $0.id == pid })?.title
        }
        return ThreadSummary(
            id: scoped, title: logMeta?.title ?? pureRawID, projectName: projectTitle ?? "",
            machineName: resolvedMachineName, previewText: "", runState: .idle, unreadCount: 0,
            isPinned: fallbackPinned ?? false, isArchived: fallbackArchived ?? (logMeta?.isArchived ?? false),
            isOwnedAgent: true, machineID: logicalEnv, status: .ready,
            projectID: logMeta?.projectID ?? "", projectTitle: projectTitle,
            projectWorkspaceRoot: logMeta?.workspaceRoot, providerID: logMeta?.providerID,
            lineageParentThreadID: logMeta?.lineageParentThreadID,
            lineageRelationship: logMeta?.lineageRelationship,
            sideChatOfThreadID: logMeta?.sideChatOfThreadID, parentThreadID: logMeta?.parentThreadID
        )
    }

    static func threadSummary(_ summary: ThreadSummary, withMachineID machineID: String) -> ThreadSummary {
        guard summary.machineID != machineID else { return summary }
        return ThreadSummary(
            id: summary.id,
            title: summary.title,
            projectName: summary.projectName,
            machineName: summary.machineName,
            previewText: summary.previewText,
            runState: summary.runState,
            unreadCount: summary.unreadCount,
            isPinned: summary.isPinned,
            isArchived: summary.isArchived,
            isOwnedAgent: summary.isOwnedAgent,
            machineID: machineID,
            status: summary.status,
            projectID: summary.projectID,
            projectTitle: summary.projectTitle,
            projectWorkspaceRoot: summary.projectWorkspaceRoot,
            updatedAt: summary.updatedAt,
            lastPromptAt: summary.lastPromptAt,
            providerID: summary.providerID,
            botSession: summary.botSession,
            botWorkKind: summary.botWorkKind,
            launchedBy: summary.launchedBy,
            launchedByVia: summary.launchedByVia,
            launchedByEnvironmentID: summary.launchedByEnvironmentID,
            lineageParentThreadID: summary.lineageParentThreadID,
            lineageRelationship: summary.lineageRelationship,
            sideChatOfThreadID: summary.sideChatOfThreadID,
            parentThreadID: summary.parentThreadID,
            launchOrigin: summary.launchOrigin,
            organizedParent: summary.organizedParent,
            childCounts: summary.childCounts
        )
    }

    /// Hydrates remote peer provider models via the phone-allowed `get_machine_new_thread_options`
    /// RPC (`crates/goat2-host-ws/src/ws/phone_policy.rs:234`, `Scope("orchestration:read")`).
    /// Never sends `subscribe_providers { machine }` on paired phone sockets (which is `LocalUiOnly`
    /// at `phone_policy.rs:522`). Deduplicated single-flight per `(transportEnv, remoteNodeID)`.
    func ensureRemoteProvidersHydrated(
        transportEnvironmentID: String,
        remoteNodeID: String,
        remoteMachineName: String? = nil
    ) async {
        let transportEnv = transportEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let nodeID = remoteNodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !transportEnv.isEmpty, !nodeID.isEmpty, nodeID != transportEnv else { return }
        if frames.catalog.transportEnvironmentID(forLocalNodeID: nodeID) == transportEnv { return }
        if let existing = frames.catalog.liveModelsByEnvironment()[nodeID], !existing.models.isEmpty {
            return
        }

        let flightKey = "\(transportEnv)::\(nodeID)"
        let resolvedName: String = {
            if let explicit = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
                return explicit
            }
            if let peer = frames.catalog.fleetPeer(nodeID: nodeID)?.label.trimmingCharacters(in: .whitespacesAndNewlines),
               !peer.isEmpty {
                return peer
            }
            return nodeID
        }()

        let task: Task<Void, Never>? = lock.withLock {
            guard socketIDByEnv[transportEnv] != nil, !revokedEnvIDs.contains(transportEnv) else {
                return nil
            }
            if let inFlight = inFlightRemoteProviderHydrationTasks[flightKey] {
                return inFlight.task
            }
            let token = UUID()
            let created = Task<Void, Never> { [weak self] in
                guard let self else { return }
                defer {
                    self.lock.withLock {
                        if self.inFlightRemoteProviderHydrationTasks[flightKey]?.token == token {
                            _ = self.inFlightRemoteProviderHydrationTasks.removeValue(forKey: flightKey)
                        }
                    }
                }
                let remoteWire: [String: Any] = ["nodeId": nodeID, "name": resolvedName]
                let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(["machine": remoteWire])
                do {
                    let raw = try await self.performCanonicalRPC(
                        environmentID: transportEnv,
                        method: "get_machine_new_thread_options",
                        paramsJSON: paramsJSON,
                        clientRequestID: UUID().uuidString,
                        timeoutMs: Self.remoteProviderHydrationTimeoutMs
                    )
                    guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return }
                    let val = (root["value"] as? [String: Any]) ?? root
                    let opts = (val["machineNewThreadOptions"] as? [String: Any])
                        ?? (root["machineNewThreadOptions"] as? [String: Any])
                        ?? val
                    guard let providers = opts["providers"] as? [[String: Any]], !providers.isEmpty else {
                        return
                    }
                    let frame: [String: Any] = ["providers": providers, "machine": remoteWire]
                    let catalogUpdated = self.frames.catalog.updateProviders(from: frame, environmentID: transportEnv)
                    let driversUpdated = self.frames.threadList.updateProviders(from: frame, environmentID: transportEnv)
                    if catalogUpdated {
                        self.handleRemoteProvidersUpdated(environmentID: nodeID)
                    }
                    if catalogUpdated || driversUpdated {
                        self.notifyWorkspaceChanged()
                    }
                } catch {
                    GoatCoreLog.warning("Remote provider hydration via get_machine_new_thread_options failed env=\(transportEnv) peer=\(nodeID): \(error)")
                }
            }
            inFlightRemoteProviderHydrationTasks[flightKey] = (token: token, task: created)
            return created
        }
        await task?.value
    }

    func cancelRemoteProviderHydrations(forTransport environmentID: String) {
        let prefix = "\(environmentID)::"
        let toCancel: [Task<Void, Never>] = lock.withLock {
            let keys = inFlightRemoteProviderHydrationTasks.keys.filter { $0.hasPrefix(prefix) }
            return keys.compactMap { inFlightRemoteProviderHydrationTasks.removeValue(forKey: $0)?.task }
        }
        for task in toCancel {
            task.cancel()
        }
    }

    /// Notifies any focused thread on `targetEnvironmentID` when its provider catalog refreshes
    /// so an already-open remote subthread immediately reflects its real model label & reasoning levels.
    func handleRemoteProvidersUpdated(environmentID targetEnvironmentID: String) {
        let focused: (envID: String, rawThreadID: String)? = surfaceLock.withLock {
            guard case .thread(let envID, let rawThreadID) = focusedThreadSurface,
                  !rawThreadID.isEmpty else {
                return nil
            }
            return (envID, rawThreadID)
        }
        guard let focused else { return }
        if focused.envID == targetEnvironmentID {
            notifyThreadChanged(environmentID: targetEnvironmentID, rawThreadID: focused.rawThreadID)
        } else if let remote = Self.parseRemoteThreadPrefix(focused.rawThreadID),
                  remote.nodeID == targetEnvironmentID {
            notifyThreadChanged(environmentID: targetEnvironmentID, rawThreadID: remote.rawThreadID)
        }
    }

    /// Extracts canonical thread metadata (`title`, `projectId`, `workspaceRoot`, `sideChatOf`,
    /// lineage, `providerID`, `archived`) from `read_page` log lines when no cached `ThreadCard` exists.
    static func extractThreadLogMetadata(from lines: [[String: Any]]) -> LiveThreadLogMetadata? {
        guard !lines.isEmpty else { return nil }
        var title: String?
        var projectID: String?
        var workspaceRoot: String?
        var sideChatOf: String?
        var parentThreadID: String?
        var lineageParent: String?
        var lineageRelationship: String?
        var providerID: String?
        var isArchived: Bool?
        var firstUserPromptText: String?

        func clean(_ raw: Any?) -> String? {
            guard let str = raw as? String else { return nil }
            let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }

        for line in lines {
            guard let type = clean(line["type"]) else { continue }
            switch type {
            case "thread.created":
                if let createdTitle = clean(line["title"]) { title = createdTitle }
                if let pid = clean(line["projectId"]) { projectID = pid }
                if let side = clean(line["sideChatOf"]) { sideChatOf = side }
                let workspaceObj = line["workspace"] as? [String: Any]
                let engineObj = line["engine"] as? [String: Any]
                if let root = clean(workspaceObj?["worktreePath"])
                    ?? clean(workspaceObj?["root"])
                    ?? clean(engineObj?["cwd"]) {
                    workspaceRoot = root
                }
                if let engine = engineObj {
                    let sel = engine["modelSelection"] as? [String: Any]
                    if let inst = clean(engine["providerInstanceId"]) ?? clean(sel?["instanceId"]) {
                        providerID = inst
                    }
                }
                let parentObj = line["parent"] as? [String: Any]
                let forkedObj = line["forkedFrom"] as? [String: Any]
                let launchedObj = line["launchedBy"] as? [String: Any]
                if let pID = clean(parentObj?["threadId"]) {
                    parentThreadID = pID
                    lineageParent = pID
                    lineageRelationship = clean(parentObj?["relationship"]) ?? clean(parentObj?["kind"]) ?? "subagent"
                } else if let fID = clean(forkedObj?["threadId"]) {
                    lineageParent = fID
                    lineageRelationship = "fork"
                } else if let lID = clean(launchedObj?["threadId"]) {
                    lineageParent = lID
                    lineageRelationship = clean(launchedObj?["kind"])
                }

            case "thread.changed":
                if let changedTitle = clean(line["title"]) { title = changedTitle }
                let sel = line["modelSelection"] as? [String: Any]
                if let inst = clean(line["providerInstanceId"]) ?? clean(sel?["instanceId"]) {
                    providerID = inst
                }
                if line.keys.contains("archivedAt") {
                    isArchived = clean(line["archivedAt"]) != nil
                }

            case "provider.switched":
                let sel = line["modelSelection"] as? [String: Any]
                if let inst = clean(line["providerInstanceId"]) ?? clean(sel?["instanceId"]) {
                    providerID = inst
                }

            case "run.accepted":
                if providerID == nil,
                   let exec = line["actualExecution"] as? [String: Any] {
                    let sel = exec["modelSelection"] as? [String: Any]
                    if let inst = clean(exec["providerInstanceId"]) ?? clean(sel?["instanceId"]) {
                        providerID = inst
                    }
                }

            case "item.completed":
                if firstUserPromptText == nil,
                   let item = line["item"] as? [String: Any],
                   clean(item["type"]) == "user_message",
                   let text = clean(item["text"]) {
                    firstUserPromptText = text
                }

            default:
                break
            }
        }

        if title == nil, let prompt = firstUserPromptText {
            let derived = LiveThreadTitleSeed.threadTitleTextFromPrompt(prompt)
            if !derived.isEmpty {
                title = LiveThreadTitleSeed.truncate(derived)
            }
        }

        guard title != nil || projectID != nil || workspaceRoot != nil || sideChatOf != nil
            || parentThreadID != nil || lineageParent != nil || providerID != nil || isArchived != nil else {
            return nil
        }
        return LiveThreadLogMetadata(
            title: title,
            projectID: projectID,
            workspaceRoot: workspaceRoot,
            sideChatOfThreadID: sideChatOf,
            parentThreadID: parentThreadID,
            lineageParentThreadID: lineageParent,
            lineageRelationship: lineageRelationship,
            providerID: providerID,
            isArchived: isArchived
        )
    }
}
