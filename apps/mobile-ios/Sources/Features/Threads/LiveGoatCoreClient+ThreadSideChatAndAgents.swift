import CoreFoundation
import Foundation

/// Remote-aware full `get_turn_item` client preserving `runId`, `machine`, and the full JSON envelope
/// (input, output, images, links, screen_cell screenshots/receipts/errors) for Build 19 lazy fetches.
public protocol GoatCoreTurnItemDetailClient: Sendable {
    func loadTurnItemRawJSON(threadID: String, itemID: String, runID: String?) async throws -> String
    func localMachineNodeID(forEnvironmentID environmentID: String) -> String?
}

public extension GoatCoreTurnItemDetailClient {
    func localMachineNodeID(forEnvironmentID environmentID: String) -> String? { nil }
}

/// Live Side Chat (`create_side_chat`), Kept Item Output (`get_turn_item`), Thread Agents,
/// Background Work, Decision History (`DecisionHistoryClientCalls`), and MCP Apps (`GoatCoreMcpAppClient`).
extension LiveGoatCoreClient {
    // MARK: - Side Chat (`create_side_chat`)

    public func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        // The side chat lives beside its main thread, on the machine that owns both.
        let rawThreadID = target.wireThreadID
        let parentID = target.cacheScopedID
        let ownerID = HostScopedThreadID.environmentID(from: parentID) ?? target.logicalEnvironmentID
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let trimmedPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedPrompt.isEmpty {
            ComposerContextSerializer.applyToSideChatPayload(&payload, prompt: trimmedPrompt, currentEnvironmentID: target.logicalEnvironmentID)
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "create_side_chat",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let sideChatObj = (root["sideChat"] as? [String: Any]) ?? root
        let childRawID = (sideChatObj["threadId"] as? String)
            ?? ((sideChatObj["thread"] as? [String: Any])?["threadId"] as? String)
            ?? (root["threadId"] as? String)
            ?? UUID().uuidString
        let scopedID = HostScopedThreadID.format(environmentID: ownerID, threadID: childRawID)
        if let existing = frames.liveThreads().first(where: { $0.id == scopedID }) {
            lastSideChats.opened(existing, of: parentID)
            return existing
        }
        let machineName = target.remoteMachineName ?? lock.withLock { pairedMachines[envID]?.displayName } ?? frames.hostLabel(for: envID) ?? envID
        let parentMeta = frames.threadCardMetadata(
            environmentID: envID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: target.remoteMachineWire?["nodeId"] as? String
        )
        let projectTitle = parentMeta?.projectID.flatMap { pid in
            frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == pid })?.title
        } ?? ""
        let started = ThreadSummary(
            id: scopedID,
            title: (sideChatObj["title"] as? String) ?? (root["title"] as? String) ?? (trimmedPrompt.isEmpty ? GoatL10n.sourceText("Side chat") : String(trimmedPrompt.prefix(60))),
            projectName: projectTitle,
            machineName: machineName,
            previewText: trimmedPrompt,
            runState: trimmedPrompt.isEmpty ? .idle : .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: ownerID,
            projectID: parentMeta?.projectID ?? "",
            updatedAt: Date(),
            sideChatOfThreadID: rawThreadID
        )
        lastSideChats.opened(started, of: parentID)
        return started
    }

    // MARK: - Kept Item Output (`get_turn_item`)

    public func loadTurnItemRawJSON(threadID: String, itemID: String, runID: String?) async throws -> String {
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        var payload = GoatMcpAppWire.turnItemParams(
            threadID: route.rawThreadID,
            itemID: itemID,
            runID: runID
        )
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(
            environmentID: route.transportEnvID,
            method: GoatMcpAppWire.turnItemMethod,
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return raw ?? ""
    }

    public func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        let raw = try await loadTurnItemRawJSON(threadID: threadID, itemID: itemID, runID: nil)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let unwrappedRoot = (root["value"] as? [String: Any]) ?? root
        let itemObj = (unwrappedRoot["turnItem"] as? [String: Any]) ?? (unwrappedRoot["item"] as? [String: Any]) ?? unwrappedRoot
        let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
        if let text = (bodyObj["output"] as? String)
            ?? (bodyObj["text"] as? String)
            ?? (bodyObj["body"] as? String)
            ?? (bodyObj["content"] as? String) {
            return text
        }
        if let outputObj = bodyObj["output"],
           let encoded = try? JSONSerialization.data(withJSONObject: outputObj, options: [.fragmentsAllowed]),
           let text = String(data: encoded, encoding: .utf8) {
            return text
        }
        return raw
    }

    // MARK: - Thread Agents & Background Work

    public func canStopThreadAgents(environmentID: String) async throws -> Bool {
        let panel = try resolvePanelTransport(for: environmentID.isEmpty ? nil : environmentID)
        guard (try? requireAttachedSocket(for: panel.transportEnvironmentID)) != nil else { return false }
        return frames.botSettings.snapshot(for: panel.transportEnvironmentID).canOperate(connected: true)
    }

    public func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        let (scopedOrRawThreadID, subagentID): (String, String) = switch target {
        case .workflow(let threadID, let subID), .agent(let threadID, let subID):
            (threadID, subID)
        }
        let route = try resolveDevSurfaceThreadRoute(
            scopedOrRawThreadID: scopedOrRawThreadID,
            explicitEnvironmentID: environmentID.isEmpty ? nil : environmentID
        )
        let logicalTargets = frames.botSettings.runtimeStore.stopAgentTargets(
            environmentID: route.logicalEnvID,
            parentRawThreadID: route.rawThreadID,
            subagentID: subagentID
        )
        let targets = (logicalTargets.isEmpty && route.logicalEnvID != route.transportEnvID)
            ? frames.botSettings.runtimeStore.stopAgentTargets(
                environmentID: route.transportEnvID,
                parentRawThreadID: route.rawThreadID,
                subagentID: subagentID
            )
            : logicalTargets
        guard !targets.isEmpty else {
            throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentNotRunning)
        }
        try await stopAgents(targets, on: route)
    }

    /// Stops one running task by the target the core made for its live row.
    func stopLiveWork(environmentID: String, threadID: String, targetJSON: String) async throws {
        guard let target = LiveGoatCoreClientProjections.parseJSONObject(targetJSON) else {
            throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentStopFailed)
        }
        let route = try resolveDevSurfaceThreadRoute(
            scopedOrRawThreadID: threadID, explicitEnvironmentID: environmentID.isEmpty ? nil : environmentID
        )
        try await stopAgents([target], on: route)
    }

    private func stopAgents(_ targets: [[String: Any]], on route: DevSurfaceThreadRoute) async throws {
        var payload: [String: Any] = ["threadId": route.rawThreadID, "targets": targets]
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let answer = try await performCanonicalRPC(
            environmentID: route.transportEnvID,
            method: "stop_agents",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        if let failure = Self.stopFailure(inAnswer: answer) { throw GoatCoreError.rpcFailure(message: failure) }
    }

    /// The host takes the command even when it stopped nothing, and says so for each target (`contracts/src/stop_agents.rs`).
    static func stopFailure(inAnswer raw: String?) -> String? {
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let value = (root["value"] as? [String: Any]) ?? root
        for result in (value["stopAgents"] as? [[String: Any]]) ?? [] {
            switch result["status"] as? String {
            case "not_running": return ThreadConversationL10n.agentNotRunning
            case "unsupported": return ThreadConversationL10n.agentStopUnsupported
            case "failed": return ThreadConversationL10n.agentStopFailed
            default: continue
            }
        }
        return nil
    }

    /// Where a provider's own agent recorded its work: among the running items, the lines this device holds, or older lines
    /// read for this alone. The roster names every agent of the thread, and a first open holds only the newest lines.
    func subagentItem(environmentID: String, threadID: String, subagentID: String) async throws -> ThreadSubagentItemRef? {
        try await searchSubagentItem(environmentID: environmentID, threadID: threadID, subagentID: subagentID, after: 0).item
    }

    /// Reads only lines newer than `after`, and says how far it got, so a repeated search leaves no line out.
    func searchSubagentItem(
        environmentID: String, threadID: String, subagentID: String, after: UInt64
    ) async throws -> (item: ThreadSubagentItemRef?, newestSeq: UInt64) {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: environmentID.isEmpty ? nil : environmentID)
        func matches(_ item: [String: Any]) -> Bool {
            (item["type"] as? String)?.lowercased() == "subagent" && (item["subagentId"] as? String ?? item["id"] as? String) == subagentID
        }
        func found(in lines: [[String: Any]]) -> ThreadSubagentItemRef? {
            for line in lines.reversed() {
                guard let item = line["item"] as? [String: Any], matches(item), let id = item["id"] as? String else { continue }
                return ThreadSubagentItemRef(itemID: id, runID: (line["runId"] as? String) ?? (item["runId"] as? String))
            }
            return nil
        }
        let running = frames.botSettings.runtimeStore
            .runningToolItems(environmentID: target.remoteMachineNodeID ?? target.logicalEnvironmentID, rawThreadID: target.wireThreadID)
        if let tool = running.last(where: { matches($0.item) }) {
            return (ThreadSubagentItemRef(itemID: tool.itemID, runID: tool.runID), after)
        }
        let held = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)
        if let item = found(in: held?.lines ?? []) { return (item, after) }
        // The first search goes on where the held lines end.
        let start = after == 0 ? held : nil
        var newest = max(after, start?.newestSeq ?? 0)
        var before = start?.oldestSeq ?? UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        while before > after + 1 {
            try Task.checkCancellation()
            let page = ThreadHistoryPageMerger.extractPageMeta(from: try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID, method: "read_page",
                paramsJSON: buildReadPageParamsJSON(
                    target: target, before: before, limit: largestPage(environmentID: target.transportEnvironmentID)
                )
            ))
            newest = max(newest, page.newestSeq ?? 0)
            if let item = found(in: page.lines) { return (item, newest) }
            guard page.hasMore, let oldest = page.oldestSeq, oldest < before else { break }
            before = oldest
        }
        return (nil, newest)
    }

    public func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        subscribeThreadRuntimeProjection(environmentID: environmentID, threadID: threadID) { client, envID, rawID in
            client.buildThreadAgentRoster(environmentID: envID, rawThreadID: rawID)
        }
    }

    public func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> {
        subscribeThreadRuntimeProjection(environmentID: environmentID, threadID: threadID) { client, envID, rawID in
            client.buildThreadBackgroundWork(environmentID: envID, rawThreadID: rawID)
        }
    }

    public func subscribeSideChats(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadSideChats, any Error> {
        subscribeThreadRuntimeProjection(environmentID: environmentID, threadID: threadID) { client, envID, rawID in
            client.buildThreadSideChats(environmentID: envID, rawThreadID: rawID)
        }
    }

    private func subscribeThreadRuntimeProjection<Value: Equatable & Sendable>(
        environmentID: String,
        threadID: String,
        project: @escaping @Sendable (LiveGoatCoreClient, String, String) -> Value
    ) -> AsyncThrowingStream<Value, any Error> {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        return AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task { [weak self] in
                guard let self else { continuation.finish(); return }
                do {
                    let envID = try self.resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
                    _ = try self.requireAttachedSocket(for: envID)
                    self.ensureThreadSubscribed(environmentID: envID, rawThreadID: rawThreadID)
                    let dedup = LiveStreamDedupBox<Value>()
                    let emit: @Sendable () -> Void = { [weak self] in
                        guard let self else { return }
                        let value = project(self, envID, rawThreadID)
                        if dedup.acceptIfChanged(value) { continuation.yield(value) }
                    }
                    emit()
                    async let wsUpdates: Void = {
                        for await _ in NotificationCenter.default.notifications(named: .goatLiveWorkspaceDidChange) {
                            if Task.isCancelled { break }
                            emit()
                        }
                    }()
                    async let threadUpdates: Void = {
                        for await note in NotificationCenter.default.notifications(named: .goatLiveThreadDidChange) {
                            if Task.isCancelled { break }
                            guard Self.threadNotificationAffectsStructuralState(
                                note.userInfo,
                                environmentID: envID,
                                rawThreadID: rawThreadID
                            ) else { continue }
                            emit()
                        }
                    }()
                    _ = await (wsUpdates, threadUpdates)
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    static func threadNotificationAffectsStructuralState(
        _ userInfo: [AnyHashable: Any]?,
        environmentID: String,
        rawThreadID: String
    ) -> Bool {
        guard let info = userInfo else { return true }
        if info["deltaText"] != nil, (info["deltaIsFinal"] as? Bool) == false { return false }
        if let notifEnv = (info["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !notifEnv.isEmpty, notifEnv != environmentID {
            return false
        }
        let notifScoped = (info["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let notifRaw = (info["rawThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            ?? notifScoped.map { HostScopedThreadID.rawThreadID(from: $0) }
        guard let notifRaw, !notifRaw.isEmpty else { return true }
        if notifRaw == rawThreadID { return true }
        if rawThreadID.hasPrefix("goat2-remote:") {
            let parts = rawThreadID.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3, String(parts[2]) == notifRaw { return true }
        }
        return false
    }

    private static func decodeRemoteThreadTarget(
        environmentID: String,
        rawThreadID: String
    ) -> (logicalEnvID: String, bareThreadID: String) {
        if rawThreadID.hasPrefix("goat2-remote:") {
            let parts = rawThreadID.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3 {
                let remoteNode = String(parts[1]).trimmingCharacters(in: .whitespacesAndNewlines)
                let bare = String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !remoteNode.isEmpty, !bare.isEmpty {
                    return (remoteNode, bare)
                }
            }
        }
        return (environmentID, rawThreadID)
    }

    private func buildThreadAgentRoster(environmentID: String, rawThreadID: String) -> ThreadAgentRoster {
        let runtime = frames.botSettings.runtimeStore
        let target = Self.decodeRemoteThreadTarget(environmentID: environmentID, rawThreadID: rawThreadID)
        let logicalEnvID = runtime.canonicalEnvironmentID(target.logicalEnvID)
        let bareThreadID = target.bareThreadID
        let hostName = lock.withLock { pairedMachines[logicalEnvID]?.displayName ?? pairedMachines[target.logicalEnvID]?.displayName }
            ?? frames.hostLabel(for: logicalEnvID) ?? frames.hostLabel(for: target.logicalEnvID) ?? logicalEnvID
        let parentScoped = HostScopedThreadID.format(environmentID: logicalEnvID, threadID: bareThreadID)
        let rawNodeScoped = HostScopedThreadID.format(environmentID: target.logicalEnvID, threadID: bareThreadID)
        let transportScoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = frames.liveThread(anyOf: [parentScoped, rawNodeScoped, transportScoped], preferring: logicalEnvID)
        let activeRunID = runtime.activeRunID(environmentID: logicalEnvID, rawThreadID: bareThreadID)
        var runs = runtime.runs(environmentID: logicalEnvID, rawThreadID: bareThreadID)
        if runs.isEmpty, activeRunID != nil || parent?.runState == .running {
            runs = [AgentRun(
                id: activeRunID ?? "run-\(bareThreadID)",
                status: .running,
                ordinal: 1,
                startedAt: parent?.updatedAt ?? Date()
            )]
        } else if let activeRunID, !runs.contains(where: { $0.id == activeRunID }) {
            runs.append(AgentRun(
                id: activeRunID,
                status: .running,
                ordinal: (runs.map(\.ordinal).max() ?? 0) + 1,
                startedAt: parent?.updatedAt ?? Date()
            ))
        }
        let latestStartedRun = runs
            .filter { $0.startedAt != nil && $0.status != .rolledBack }
            .max(by: { $0.ordinal < $1.ordinal })
        let parentFallbackRunID = activeRunID ?? latestStartedRun?.id
        let childDraftRunIDs = runtime.childDraftRunIDs(environmentID: logicalEnvID, rawThreadID: bareThreadID)

        // RN `threadRegistry.ts:175-186` + `threadSubagents.ts:32-117`:
        // Only subagents (`parent.threadId` local subagents + remote `delegate_task` subagents) belong in
        // the floating capsule & Agents sheet — NEVER launched subthreads (`thread.launch` / `.subthread`)!
        let childRecords = runtime.childThreads(environmentID: logicalEnvID, parentRawThreadID: bareThreadID)
            .filter { $0.childKind == .subagent }
        // First pass: collect displayHost -> distinct environmentIDs so duplicate peer display names
        // are detected symmetrically before constructing any AgentSnapshot or hostEnvironments entry.
        var hostLabelTargets: [String: Set<String>] = [hostName: [logicalEnvID]]
        for child in childRecords where child.childEnvironmentID != logicalEnvID {
            let displayHost = child.remoteHost ?? child.childEnvironmentID
            hostLabelTargets[displayHost, default: []].insert(child.childEnvironmentID)
        }
        var agents: [AgentSnapshot] = []
        var metadataByAgentID: [String: String] = [:]
        // `hostEnvironments` maps host key -> canonical target environmentID (ThreadAgentsViewModel.swift:83).
        var hostEnvironments: [String: String] = [environmentID: environmentID]
        hostEnvironments[logicalEnvID] = logicalEnvID
        if (hostLabelTargets[hostName]?.count ?? 0) <= 1 {
            hostEnvironments[hostName] = logicalEnvID
        }
        for child in childRecords {
            let isRemote = child.childEnvironmentID != logicalEnvID
            let displayHost = child.remoteHost ?? child.childEnvironmentID
            let resolvedRemoteHost: String?
            if isRemote {
                hostEnvironments[child.childEnvironmentID] = child.childEnvironmentID
                if (hostLabelTargets[displayHost]?.count ?? 0) > 1 {
                    resolvedRemoteHost = child.childEnvironmentID
                } else {
                    hostEnvironments[displayHost] = child.childEnvironmentID
                    resolvedRemoteHost = displayHost
                }
            } else {
                resolvedRemoteHost = nil
            }
            let scopedChildID = HostScopedThreadID.format(environmentID: child.childEnvironmentID, threadID: child.rawThreadID)
            let snapshotID = isRemote ? "\(child.childEnvironmentID)::\(child.rawThreadID)" : child.rawThreadID
            // RN `threadProjectionSubagents.ts:278-282`: preserve the spawning turn's `runId` from `child.started`,
            // fall back to `parentFallbackRunID` ONLY for active subagents, and skip historical settled child
            // cards that are not linked to any replayed turn so idle threads never inflate into "N done".
            let draftRun = childDraftRunIDs[child.rawThreadID] ?? childDraftRunIDs[snapshotID]
            let resolvedChildRunID: String?
            if let draftRun, !draftRun.isEmpty {
                resolvedChildRunID = draftRun
            } else if child.status.isActive {
                resolvedChildRunID = parentFallbackRunID
            } else {
                continue
            }
            agents.append(AgentSnapshot(
                id: snapshotID, threadID: rawThreadID, runID: resolvedChildRunID,
                title: child.title, prompt: child.title, status: child.status,
                progress: nil, result: nil,
                childThreadID: isRemote ? nil : scopedChildID,
                remoteHost: resolvedRemoteHost,
                remoteThreadID: isRemote ? scopedChildID : nil,
                workflowName: nil, isWorkflow: false,
                origin: .appOwned, driver: nil, nativeTaskID: nil, nativeRefStrong: false,
                startedAt: child.updatedAt, completedAt: child.status.isTerminal ? child.updatedAt : nil,
                updatedAt: child.updatedAt,
                childKind: .subagent
            ))
            metadataByAgentID[snapshotID] = isRemote ? displayHost : hostName
        }
        let latestStartedAt = latestStartedRun?.startedAt
        for native in runtime.nativeAgents(environmentID: logicalEnvID, rawThreadID: bareThreadID) {
            // A settled runless native agent from an earlier turn must not outlive a newer started run.
            if !native.status.isActive, native.runID.isEmpty,
               let latestStartedAt, native.updatedAt < latestStartedAt {
                continue
            }
            agents.append(AgentSnapshot(
                id: native.subagentID, threadID: rawThreadID,
                runID: native.runID.isEmpty ? nil : native.runID,
                title: native.title, prompt: native.task.isEmpty ? native.title : native.task,
                status: native.status, progress: nil, result: nil, childThreadID: nil,
                remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false,
                origin: .providerNative, driver: native.driver, nativeTaskID: native.subagentID,
                nativeRefStrong: !native.runID.isEmpty,
                startedAt: native.updatedAt, completedAt: native.status.isTerminal ? native.updatedAt : nil,
                updatedAt: native.updatedAt,
                childKind: .subagent
            ))
            metadataByAgentID[native.subagentID] = native.driver
        }
        return ThreadAgentRoster(
            runs: runs, agents: agents, hostEnvironments: hostEnvironments,
            metadataByAgentID: metadataByAgentID, workflowGroups: []
        )
    }

    public func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        let target = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID.isEmpty ? nil : environmentID
        )
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "stop_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }

    private func buildThreadBackgroundWork(environmentID: String, rawThreadID: String) -> ThreadBackgroundWork {
        let runtime = frames.botSettings.runtimeStore
        let target = Self.decodeRemoteThreadTarget(environmentID: environmentID, rawThreadID: rawThreadID)
        let logicalEnvID = runtime.canonicalEnvironmentID(target.logicalEnvID)
        let bareThreadID = target.bareThreadID
        let scoped = HostScopedThreadID.format(environmentID: logicalEnvID, threadID: bareThreadID)
        let transportScoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = frames.liveThread(anyOf: [scoped, transportScoped], preferring: logicalEnvID)
        let parentBusy = runtime.activeRunID(environmentID: logicalEnvID, rawThreadID: bareThreadID) != nil
            || parent?.runState == .running
        let canOperate = frames.botSettings.snapshot(for: environmentID).canOperate(connected: true)

        var items: [ThreadBackgroundWork.Item] = []
        // Background work tracks active subagents (local parent.threadId + remote delegate_task), never independent launched subthreads.
        for child in runtime.childThreads(environmentID: logicalEnvID, parentRawThreadID: bareThreadID)
            where child.childKind == .subagent && child.status.isActive {
            items.append(ThreadBackgroundWork.Item(
                taskID: child.rawThreadID, kind: .subagent, label: child.title, description: child.remoteHost,
                childThreadID: HostScopedThreadID.format(environmentID: child.childEnvironmentID, threadID: child.rawThreadID),
                waiting: child.status == .waiting
            ))
        }
        for native in runtime.nativeAgents(environmentID: logicalEnvID, rawThreadID: bareThreadID) where native.status.isActive {
            items.append(ThreadBackgroundWork.Item(
                taskID: native.subagentID, kind: .subagent, label: native.title,
                description: native.task.isEmpty ? nil : native.task, childThreadID: nil,
                waiting: native.status == .waiting
            ))
        }
        for task in runtime.backgroundTasks(environmentID: logicalEnvID, rawThreadID: bareThreadID) {
            items.append(ThreadBackgroundWork.Item(
                taskID: task.taskID, kind: task.kind, label: task.label,
                description: task.description, childThreadID: nil, waiting: task.waiting
            ))
        }
        return ThreadBackgroundWork(
            items: items, parentBusy: parentBusy,
            canOperateThread: canOperate, delegatesChildStopToParent: true
        )
    }
}

private final class LiveStreamDedupBox<Value: Equatable & Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var lastValue: Value?

    func acceptIfChanged(_ value: Value) -> Bool {
        lock.withLock {
            guard value != lastValue else { return false }
            lastValue = value
            return true
        }
    }
}

// MARK: - DecisionHistoryClientCalls

extension LiveGoatCoreClient: DecisionHistoryClientCalls {
    public func decisionHistoryItems(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        _ = includeClosed
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        try? bridge.subscribeTopic(
            socketID: socketID, environmentID: envID, topic: "subscribe_inbox",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["acceptParts": true]), cursor: nil
        )
        let inboxItems = frames.liveInboxItems(environmentID: envID)
        let hostName = lock.withLock { pairedMachines[envID]?.displayName } ?? frames.hostLabel(for: envID) ?? envID
        let capped = Array(inboxItems.prefix(max(1, limit)))
        let mapped: [DecisionHistoryItem] = capped.map { item in
            let options = (item.decision?.options ?? []).map {
                DecisionHistoryOption(id: $0.id, label: $0.label, consequence: $0.consequence)
            }
            let questions = item.questions.map { q in
                DecisionHistoryQuestion(
                    id: q.id, question: q.question,
                    options: q.options.map {
                        DecisionHistoryQuestionOption(label: $0.label, description: $0.description ?? "", value: $0.value)
                    }
                )
            }
            return DecisionHistoryItem(
                id: item.id, environmentID: envID, host: hostName, title: item.title,
                context: item.summary, status: .open, requiredProfile: "owner",
                humanRequired: item.kind == .handoff || item.kind == .secret,
                pendingQuestions: questions, options: options,
                recommendedOptionID: item.decision?.recommendedOptionID
            )
        }
        return DecisionHistoryPage(items: mapped, truncated: inboxItems.count > capped.count, unavailableHosts: [])
    }
}

extension DeferredLiveGoatCoreClient: DecisionHistoryClientCalls {
    func decisionHistoryItems(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        guard let calls = resolveForPenPairing() as? any DecisionHistoryClientCalls else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadDecisions(\(environmentID))")
        }
        return try await calls.decisionHistoryItems(environmentID: environmentID, includeClosed: includeClosed, limit: limit)
    }
}

extension CutoverGatedGoatCoreClient: DecisionHistoryClientCalls {
    public func decisionHistoryItems(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        try await ensureCutoverAllowed(operation: "loading decisions")
        guard let calls = underlying as? any DecisionHistoryClientCalls else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadDecisions(\(environmentID))")
        }
        return try await calls.decisionHistoryItems(environmentID: environmentID, includeClosed: includeClosed, limit: limit)
    }
}

// MARK: - GoatCoreMcpAppClient

extension LiveGoatCoreClient: GoatCoreMcpAppClient {
    public func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        let resolved = try resolveReadPageTarget(
            threadID: target.threadID,
            machineID: target.environmentID ?? HostScopedThreadID.environmentID(from: target.threadID)
        )
        let envID: String
        if let remoteNode = resolved.remoteMachineWire?["nodeId"] as? String, !remoteNode.isEmpty {
            let canDirect = lock.withLock {
                pairedMachines[remoteNode] != nil && socketIDByEnv[remoteNode] != nil && !revokedEnvIDs.contains(remoteNode)
            }
            guard canDirect else { throw GoatCoreError.mcpAppRefused(reason: "remote-mcp-app-requires-direct-pairing") }
            envID = remoteNode
        } else {
            envID = resolved.transportEnvironmentID
        }
        let normalizedTarget = GoatMcpAppTarget(threadID: resolved.wireThreadID, itemID: target.itemID, environmentID: envID)
        let params = try GoatMcpAppWire.requestParams(normalizedTarget, request)
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: GoatMcpAppWire.requestMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return Data((raw ?? "{}").utf8) }
        let unwrappedKey: String? = switch request {
        case .toolInfo: "mcpToolInfo"
        case .callTool: "mcpCallTool"
        case .readResource: "mcpReadResource"
        case .updateModelContext: nil
        }
        if let key = unwrappedKey, let inner = root[key],
           let encoded = try? JSONSerialization.data(withJSONObject: inner, options: [.fragmentsAllowed]) {
            return encoded
        }
        return Data((raw ?? "{}").utf8)
    }

    public func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        let resolved = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID ?? HostScopedThreadID.environmentID(from: threadID)
        )
        let envID = resolved.transportEnvironmentID
        var params = GoatMcpAppWire.assetURLParams(threadID: resolved.wireThreadID, attachmentID: attachmentID)
        if let machine = resolved.remoteMachineWire { params["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: GoatMcpAppWire.assetURLMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let assetObj = (root["assetUrl"] as? [String: Any]) ?? root
        guard let relativeURL = (assetObj["relativeUrl"] as? String) ?? (assetObj["url"] as? String), !relativeURL.isEmpty else {
            throw GoatCoreError.mcpAppRefused(reason: "asset-url-missing")
        }
        let expiresAt: Date = LiveGoatCoreClientProjections.uint64Value(assetObj["expiresAt"])
            .flatMap { $0 > 0 ? Date(timeIntervalSince1970: Double($0) / 1000.0) : nil }
            ?? Date().addingTimeInterval(300)
        if let direct = URL(string: relativeURL), let scheme = direct.scheme?.lowercased(), scheme == "http" || scheme == "https" {
            return GoatMcpAppAssetURL(url: direct, expiresAt: expiresAt)
        }
        guard Self.isSentAttachmentAssetPath(relativeURL) else { throw GoatCoreError.mcpAppRefused(reason: "asset-url-invalid") }
        let httpReq = try makePenHttpRequest(environmentID: envID, method: "GET", path: relativeURL, timeoutMs: 30_000)
        let resp = try await bridge.penHttpFetchData(request: httpReq, maxBytes: 25 * 1024 * 1024)
        guard (200..<300).contains(resp.status) else { throw GoatCoreError.mcpAppRefused(reason: "asset-fetch-failed") }
        let filename = URL(fileURLWithPath: relativeURL).lastPathComponent
        let contentType = resp.contentType.isEmpty ? "text/html; charset=utf-8" : resp.contentType
        let loopbackURL = try LiveLoopbackAssetServer.shared.register(
            environmentID: envID, data: resp.data, contentType: contentType,
            filename: filename.isEmpty ? "\(attachmentID).html" : filename, expiresAt: expiresAt
        )
        return GoatMcpAppAssetURL(url: loopbackURL, expiresAt: expiresAt)
    }

    public func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        let resolved = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID ?? HostScopedThreadID.environmentID(from: threadID)
        )
        var params = GoatMcpAppWire.turnItemParams(threadID: resolved.wireThreadID, itemID: itemID, runID: runID)
        if let machine = resolved.remoteMachineWire { params["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: resolved.transportEnvironmentID, method: GoatMcpAppWire.turnItemMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let itemObj = (root["turnItem"] as? [String: Any]) ?? (root["item"] as? [String: Any]) ?? root
        let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
        let rawArgs = bodyObj["input"] ?? itemObj["input"] ?? bodyObj["arguments"] ?? itemObj["arguments"]
        let rawResult = bodyObj["output"] ?? itemObj["output"] ?? bodyObj["result"] ?? itemObj["result"]
        let argsData = rawArgs.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .fragmentsAllowed) }
        let resData = rawResult.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .fragmentsAllowed) }
        return GoatMcpAppToolCall(arguments: argsData, result: resData)
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreMcpAppClient {
    private func mcpClient(_ op: String) throws -> any GoatCoreMcpAppClient {
        guard let mcp = resolveForPenPairing() as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: op)
        }
        return mcp
    }
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        try await mcpClient("mcpAppRequest").mcpAppRequest(target, request)
    }
    func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        try await mcpClient("mcpAppAssetURL").mcpAppAssetURL(threadID: threadID, environmentID: environmentID, attachmentID: attachmentID)
    }
    func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        try await mcpClient("mcpAppToolCall").mcpAppToolCall(threadID: threadID, environmentID: environmentID, itemID: itemID, runID: runID)
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreMcpAppClient {
    private func forwardMcp<T: Sendable>(_ label: String, _ op: String, _ call: @Sendable (any GoatCoreMcpAppClient) async throws -> T) async throws -> T {
        try await ensureCutoverAllowed(operation: label)
        guard let mcp = underlying as? any GoatCoreMcpAppClient else { throw GoatCoreError.coreBindingNotAttached(operation: op) }
        return try await call(mcp)
    }
    public func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        try await forwardMcp("running MCP app request", "mcpAppRequest") { try await $0.mcpAppRequest(target, request) }
    }
    public func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        try await forwardMcp("loading MCP app asset", "mcpAppAssetURL") { try await $0.mcpAppAssetURL(threadID: threadID, environmentID: environmentID, attachmentID: attachmentID) }
    }
    public func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        try await forwardMcp("loading MCP app tool call", "mcpAppToolCall") { try await $0.mcpAppToolCall(threadID: threadID, environmentID: environmentID, itemID: itemID, runID: runID) }
    }
}

// MARK: - GoatCoreTurnItemDetailClient

extension LiveGoatCoreClient: GoatCoreTurnItemDetailClient {
    public func localMachineNodeID(forEnvironmentID environmentID: String) -> String? {
        let env = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !env.isEmpty else { return nil }
        return lock.withLock { pairedMachines[env]?.nodeID }?.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreTurnItemDetailClient {
    public func loadTurnItemRawJSON(threadID: String, itemID: String, runID: String?) async throws -> String {
        if let detailClient = resolveForPenPairing() as? any GoatCoreTurnItemDetailClient {
            return try await detailClient.loadTurnItemRawJSON(threadID: threadID, itemID: itemID, runID: runID)
        }
        return try await loadKeptItemOutput(threadID: threadID, itemID: itemID)
    }

    public func localMachineNodeID(forEnvironmentID environmentID: String) -> String? {
        (resolveForPenPairing() as? any GoatCoreTurnItemDetailClient)?.localMachineNodeID(forEnvironmentID: environmentID)
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreTurnItemDetailClient {
    public func loadTurnItemRawJSON(threadID: String, itemID: String, runID: String?) async throws -> String {
        try await ensureCutoverAllowed(operation: "loading turn item detail")
        if let detailClient = underlying as? any GoatCoreTurnItemDetailClient {
            return try await detailClient.loadTurnItemRawJSON(threadID: threadID, itemID: itemID, runID: runID)
        }
        return try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID)
    }

    public func localMachineNodeID(forEnvironmentID environmentID: String) -> String? {
        (underlying as? any GoatCoreTurnItemDetailClient)?.localMachineNodeID(forEnvironmentID: environmentID)
    }
}
