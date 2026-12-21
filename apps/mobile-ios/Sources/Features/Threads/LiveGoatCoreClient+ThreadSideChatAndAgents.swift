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
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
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
        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: childRawID)
        if let existing = frames.liveThreads(environmentID: envID).first(where: { $0.id == scopedID }) {
            return existing
        }
        let machineName = lock.withLock { pairedMachines[envID]?.displayName } ?? frames.hostLabel(for: envID) ?? envID
        let parentMeta = frames.threadCardMetadata(
            environmentID: envID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: target.remoteMachineWire?["nodeId"] as? String
        )
        let projectTitle = parentMeta?.projectID.flatMap { pid in
            frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == pid })?.title
        } ?? ""
        return ThreadSummary(
            id: scopedID,
            title: (sideChatObj["title"] as? String) ?? (root["title"] as? String) ?? (trimmedPrompt.isEmpty ? "Side chat" : String(trimmedPrompt.prefix(60))),
            projectName: projectTitle,
            machineName: machineName,
            previewText: trimmedPrompt,
            runState: trimmedPrompt.isEmpty ? .idle : .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: envID,
            projectID: parentMeta?.projectID ?? "",
            updatedAt: Date(),
            sideChatOfThreadID: rawThreadID
        )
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
            throw GoatCoreError.rpcFailure(message: "That agent is no longer running.")
        }
        var payload: [String: Any] = ["threadId": route.rawThreadID, "targets": targets]
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: route.transportEnvID,
            method: "stop_agents",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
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

    private func buildThreadAgentRoster(environmentID: String, rawThreadID: String) -> ThreadAgentRoster {
        let all = frames.liveThreads(environmentID: environmentID)
        let hostName = lock.withLock { pairedMachines[environmentID]?.displayName }
            ?? frames.hostLabel(for: environmentID) ?? environmentID
        let parentScoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = all.first(where: { $0.id == parentScoped })
        let runtime = frames.botSettings.runtimeStore
        let activeRunID = runtime.activeRunID(environmentID: environmentID, rawThreadID: rawThreadID)
        let runStatus: AgentRunStatus = (activeRunID != nil || parent?.runState == .running) ? .running : .completed
        let resolvedRunID = activeRunID ?? "run-\(rawThreadID)"
        let runs: [AgentRun] = (parent != nil || activeRunID != nil)
            ? [AgentRun(id: resolvedRunID, status: runStatus, ordinal: 1, startedAt: parent?.updatedAt)]
            : []

        let childRecords = runtime.childThreads(environmentID: environmentID, parentRawThreadID: rawThreadID)
        // First pass: collect displayHost -> distinct environmentIDs so duplicate peer display names
        // are detected symmetrically before constructing any AgentSnapshot or hostEnvironments entry.
        var hostLabelTargets: [String: Set<String>] = [hostName: [environmentID]]
        for child in childRecords where child.childEnvironmentID != environmentID {
            let displayHost = child.remoteHost ?? child.childEnvironmentID
            hostLabelTargets[displayHost, default: []].insert(child.childEnvironmentID)
        }
        var agents: [AgentSnapshot] = []
        var metadataByAgentID: [String: String] = [:]
        // `hostEnvironments` maps host key -> canonical target environmentID (ThreadAgentsViewModel.swift:83).
        var hostEnvironments: [String: String] = [environmentID: environmentID]
        if (hostLabelTargets[hostName]?.count ?? 0) <= 1 {
            hostEnvironments[hostName] = environmentID
        }
        for child in childRecords {
            let isRemote = child.childEnvironmentID != environmentID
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
            agents.append(AgentSnapshot(
                id: snapshotID, threadID: rawThreadID, runID: child.activeRunID ?? resolvedRunID,
                title: child.title, prompt: child.title, status: child.status,
                progress: nil, result: nil,
                childThreadID: isRemote ? nil : scopedChildID,
                remoteHost: resolvedRemoteHost,
                remoteThreadID: isRemote ? scopedChildID : nil,
                workflowName: nil, isWorkflow: false,
                origin: .appOwned, driver: nil, nativeTaskID: nil, nativeRefStrong: false,
                startedAt: child.updatedAt, completedAt: child.status.isTerminal ? child.updatedAt : nil,
                updatedAt: child.updatedAt,
                childKind: child.childKind
            ))
            metadataByAgentID[snapshotID] = isRemote ? displayHost : hostName
        }
        for native in runtime.nativeAgents(environmentID: environmentID, rawThreadID: rawThreadID) {
            agents.append(AgentSnapshot(
                id: native.subagentID, threadID: rawThreadID,
                runID: native.runID.isEmpty ? resolvedRunID : native.runID,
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
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = frames.liveThreads(environmentID: environmentID).first(where: { $0.id == scoped })
        let runtime = frames.botSettings.runtimeStore
        let parentBusy = runtime.activeRunID(environmentID: environmentID, rawThreadID: rawThreadID) != nil
            || parent?.runState == .running
        let canOperate = frames.botSettings.snapshot(for: environmentID).canOperate(connected: true)

        var items: [ThreadBackgroundWork.Item] = []
        // Background work tracks active subagents (local parent.threadId + remote delegate_task), never independent launched subthreads.
        for child in runtime.childThreads(environmentID: environmentID, parentRawThreadID: rawThreadID)
            where child.childKind == .subagent && child.status.isActive {
            items.append(ThreadBackgroundWork.Item(
                taskID: child.rawThreadID, kind: .subagent, label: child.title, description: child.remoteHost,
                childThreadID: HostScopedThreadID.format(environmentID: child.childEnvironmentID, threadID: child.rawThreadID),
                waiting: child.status == .waiting
            ))
        }
        for native in runtime.nativeAgents(environmentID: environmentID, rawThreadID: rawThreadID) where native.status.isActive {
            items.append(ThreadBackgroundWork.Item(
                taskID: native.subagentID, kind: .subagent, label: native.title,
                description: native.task.isEmpty ? nil : native.task, childThreadID: nil,
                waiting: native.status == .waiting
            ))
        }
        for task in runtime.backgroundTasks(environmentID: environmentID, rawThreadID: rawThreadID) {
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

// MARK: - Build 19 Turn Item Detail & Search Result Parser

/// Parses `get_turn_item` payloads matching RN `itemDetail.ts` (full input, output text, links, images, ScreenCell merge).
public enum ThreadWorkItemDetailParser {
    private static let maxBlockDepth = 4
    private static let maxImages = 8
    private static let supportedImageMimes: Set<String> = ["image/png", "image/jpeg", "image/jpg", "image/webp", "image/gif"]

    /// Parses raw `get_turn_item` JSON (or plain text fallback from mock `loadKeptItemOutput`) into a full detail record.
    public static func parse(rawJSON: String, activity: ThreadFeedActivity) -> ThreadWorkItemFetchedDetail? {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(trimmed) else {
            if isNonObjectJSONLiteral(trimmed) { return nil }
            return ThreadWorkItemFetchedDetail(outputText: rawJSON)
        }
        let unwrapped = (root["value"] as? [String: Any]) ?? root
        let itemObj = (unwrapped["turnItem"] as? [String: Any])
            ?? (unwrapped["item"] as? [String: Any])
            ?? unwrapped
        let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
        let rawType = ((bodyObj["type"] as? String) ?? (itemObj["type"] as? String) ?? "").lowercased()

        let rawInput = bodyObj["input"] ?? itemObj["input"] ?? bodyObj["arguments"] ?? itemObj["arguments"] ?? bodyObj["command"]
        let callText = formatInputValue(rawInput, isCommand: activity.kind == .commandExecution || rawType == "command_execution")
        let rawOutput = bodyObj["output"] ?? itemObj["output"] ?? bodyObj["result"] ?? itemObj["result"] ?? bodyObj["text"]

        let links = collectOutputLinks(rawOutput, depth: 0)
        var images = collectBase64Images(rawOutput)
        let outputText = formatOutputValue(rawOutput, hasImageBlocks: !images.isEmpty, omitLinks: !links.isEmpty)
        let exitCode = (bodyObj["exitCode"] as? NSNumber)?.intValue ?? (itemObj["exitCode"] as? NSNumber)?.intValue

        var parsedScreenCell: ThreadScreenCellData?
        if activity.screenCell != nil || rawType == "screen_cell" {
            let toolName = (bodyObj["toolName"] as? String) ?? (itemObj["toolName"] as? String) ?? ""
            let fresh = rawType == "screen_cell"
                ? ThreadScreenCellParser.parseScreenCellItem(bodyObj, hostTitle: activity.label)
                : (ThreadScreenCellParser.parseDynamicToolScreenCell(
                    bodyObj, toolName: toolName.isEmpty ? "screen_run" : toolName,
                    hostTitle: activity.label, lifecycle: activity.lifecycle
                ) ?? ThreadScreenCellParser.parseScreenCellItem(bodyObj, hostTitle: activity.label))
            parsedScreenCell = mergeScreenCell(existing: activity.screenCell, fetched: fresh)
            if let sc = parsedScreenCell {
                for img in sc.images where !images.contains(where: { $0.id == img.attachmentID }) {
                    images.append(.attachment(img))
                }
            }
        }

        let detail = ThreadWorkItemFetchedDetail(
            callText: callText, outputText: outputText, links: links,
            images: images, screenCell: parsedScreenCell, exitCode: exitCode
        )
        return detail.hasRenderableContent ? detail : nil
    }

    private static func mergeScreenCell(existing: ThreadScreenCellData?, fetched: ThreadScreenCellData) -> ThreadScreenCellData {
        guard let existing else { return fetched }
        return ThreadScreenCellData(
            title: fetched.usesActionFallbackTitle ? existing.title : fetched.title,
            usesActionFallbackTitle: fetched.usesActionFallbackTitle && existing.usesActionFallbackTitle,
            targetLabel: fetched.targetLabel ?? existing.targetLabel, targetKind: fetched.targetKind ?? existing.targetKind,
            activityLabel: fetched.activityLabel ?? existing.activityLabel, actionCount: fetched.actionCount ?? existing.actionCount,
            action: fetched.action == "run" ? existing.action : fetched.action, status: fetched.status,
            durationMs: fetched.durationMs ?? existing.durationMs, durationLabel: fetched.durationLabel ?? existing.durationLabel,
            images: fetched.images.isEmpty ? existing.images : fetched.images,
            receipts: fetched.receipts.isEmpty ? existing.receipts : fetched.receipts,
            diagnosticNote: fetched.diagnosticNote ?? existing.diagnosticNote,
            engineLabel: fetched.engineLabel ?? existing.engineLabel, engineReason: fetched.engineReason ?? existing.engineReason
        )
    }

    private static func formatInputValue(_ raw: Any?, isCommand: Bool) -> String? {
        guard let raw else { return nil }
        if isCommand, let str = raw as? String { return str.feedTrimmedNonEmpty }
        if LiveGoatCoreClientFeedProjection.isSummarizedValue(raw) {
            return LiveGoatCoreClientFeedProjection.summarizedSummaryText(raw)
        }
        if let dict = raw as? [String: Any], !dict.isEmpty {
            let lines = dict.keys.sorted().compactMap { key -> String? in
                guard let val = dict[key], !(val is NSNull) else { return "\(key) null" }
                if let s = val as? String { return s.isEmpty ? "\(key) \"\"" : "\(key) \(s)" }
                if let encoded = prettyJSONString(val, pretty: false) { return "\(key) \(encoded)" }
                return "\(key) \(val)"
            }
            return lines.isEmpty ? nil : lines.joined(separator: "\n")
        }
        return formatOutputValue(raw, hasImageBlocks: false, omitLinks: false)
    }

    private static func formatOutputValue(_ raw: Any?, hasImageBlocks: Bool, omitLinks: Bool) -> String? {
        guard let raw, !(raw is NSNull) else { return nil }
        if let text = textFromBlocks(raw, depth: 0, omitImages: hasImageBlocks, omitLinks: omitLinks) {
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : prettyJSONIfObject(trimmed)
        }
        return prettyJSONString(raw, pretty: true)
    }

    private static func textFromBlocks(_ value: Any, depth: Int, omitImages: Bool, omitLinks: Bool) -> String? {
        guard depth <= maxBlockDepth else { return nil }
        if let str = value as? String { return str }
        if let arr = value as? [Any] {
            let parts = arr.map { textFromBlocks($0, depth: depth + 1, omitImages: omitImages, omitLinks: omitLinks) }
            guard parts.allSatisfy({ $0 != nil }) else { return nil }
            return parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n")
        }
        guard let dict = value as? [String: Any] else { return nil }
        let blockType = (dict["type"] as? String)?.lowercased()
        if blockType == "text", let text = dict["text"] as? String { return text }
        if blockType == "image" { return omitImages ? "" : "[image]" }
        if omitLinks, parseOutputLink(dict) != nil { return "" }
        if blockType == "resource_link", let uri = dict["uri"] as? String { return uri }
        if blockType == "resource", let res = dict["resource"] as? [String: Any] {
            if let text = res["text"] as? String { return text }
            if let uri = res["uri"] as? String { return uri }
        }
        let nonErrKeys = dict.keys.filter { $0 != "isError" && $0 != "is_error" }
        if nonErrKeys == ["content"], let content = dict["content"] {
            return textFromBlocks(content, depth: depth + 1, omitImages: omitImages, omitLinks: omitLinks)
        }
        if Set(nonErrKeys) == ["content", "structuredContent"], let content = dict["content"] {
            if let text = textFromBlocks(content, depth: depth + 1, omitImages: omitImages, omitLinks: omitLinks),
               !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return text
            }
            if omitLinks, !collectOutputLinks(content, depth: depth + 1).isEmpty { return "" }
            return dict["structuredContent"].flatMap { prettyJSONString($0, pretty: true) }
        }
        return nil
    }

    private static func collectOutputLinks(_ raw: Any?, depth: Int) -> [ThreadWorkItemOutputLink] {
        guard depth <= maxBlockDepth, let raw else { return [] }
        if let arr = raw as? [Any] {
            return arr.flatMap { collectOutputLinks($0, depth: depth + 1) }
        }
        guard let dict = raw as? [String: Any] else { return [] }
        if let link = parseOutputLink(dict) { return [link] }
        let nonErrKeys = Set(dict.keys.filter { $0 != "isError" && $0 != "is_error" })
        if nonErrKeys.contains("content"), nonErrKeys.isSubset(of: ["content", "structuredContent"]) {
            return collectOutputLinks(dict["content"], depth: depth + 1)
        }
        return []
    }

    private static func parseOutputLink(_ dict: [String: Any]) -> ThreadWorkItemOutputLink? {
        let blockType = (dict["type"] as? String)?.lowercased()
        if blockType == "resource_link", let uri = (dict["uri"] as? String)?.feedTrimmedNonEmpty {
            let name = (dict["title"] as? String)?.feedTrimmedNonEmpty
                ?? (dict["name"] as? String)?.feedTrimmedNonEmpty
                ?? uri
            return ThreadWorkItemOutputLink(uri: uri, name: name)
        }
        if blockType == "resource", let res = dict["resource"] as? [String: Any],
           res["text"] as? String == nil,
           let uri = (res["uri"] as? String)?.feedTrimmedNonEmpty {
            let name = (res["title"] as? String)?.feedTrimmedNonEmpty
                ?? (res["name"] as? String)?.feedTrimmedNonEmpty
                ?? uri
            return ThreadWorkItemOutputLink(uri: uri, name: name)
        }
        return nil
    }

    private static func collectBase64Images(_ raw: Any?) -> [ThreadWorkItemOutputImage] {
        guard let raw else { return [] }
        let blocks: [Any]
        if let arr = raw as? [Any] { blocks = arr }
        else if let dict = raw as? [String: Any], let arr = dict["content"] as? [Any] { blocks = arr }
        else { blocks = [raw] }
        var images: [ThreadWorkItemOutputImage] = []
        for (idx, block) in blocks.enumerated() {
            guard images.count < maxImages,
                  let dict = block as? [String: Any],
                  (dict["type"] as? String)?.lowercased() == "image" else { continue }
            let source = dict["source"] as? [String: Any]
            if let source, (source["type"] as? String)?.lowercased() != "base64" { continue }
            let mime = ((source?["media_type"] as? String) ?? (dict["mimeType"] as? String) ?? "").lowercased()
            guard supportedImageMimes.contains(mime) else { continue }
            let b64 = (source?["data"] as? String) ?? (dict["data"] as? String) ?? ""
            guard !b64.isEmpty, let data = Data(base64Encoded: b64, options: .ignoreUnknownCharacters), !data.isEmpty else { continue }
            images.append(.base64(id: "b64-\(idx)-\(data.count)", mimeType: mime, data: data))
        }
        return images
    }

    private static func prettyJSONString(_ raw: Any, pretty: Bool) -> String? {
        guard JSONSerialization.isValidJSONObject(raw) else {
            if let s = raw as? String { return s }
            // Distinguish CFBoolean from integer 0/1 (`NSNumber(0) as? Bool` bridges to `false` on Darwin).
            if let n = raw as? NSNumber {
                return CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : n.stringValue
            }
            if let b = raw as? Bool { return b ? "true" : "false" }
            return nil
        }
        let opts: JSONSerialization.WritingOptions = pretty ? [.prettyPrinted, .sortedKeys] : [.sortedKeys]
        guard let data = try? JSONSerialization.data(withJSONObject: raw, options: opts),
              let str = String(data: data, encoding: .utf8),
              str != "{}", str != "[]" else { return nil }
        return str
    }

    private static func prettyJSONIfObject(_ text: String) -> String {
        guard text.hasPrefix("{") || text.hasPrefix("["),
              let data = text.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data),
              let pretty = prettyJSONString(obj, pretty: true) else { return text }
        return pretty
    }

    private static func isNonObjectJSONLiteral(_ trimmed: String) -> Bool {
        guard let data = trimmed.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return false
        }
        return !(parsed is String)
    }
}
