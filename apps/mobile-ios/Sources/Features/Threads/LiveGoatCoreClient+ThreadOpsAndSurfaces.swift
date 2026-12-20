import Foundation

/// Live Thread Chrome, Side Chat, Kept Item Output, Thread Agents, Background Work,
/// Decision History (`DecisionHistoryClientCalls`), MCP Apps (`GoatCoreMcpAppClient`),
/// and Thread Board (`GoatThreadBoardProviding`) bindings across `LiveGoatCoreClient`,
/// `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient`.
extension LiveGoatCoreClient {
    // MARK: - Side Chat (`create_side_chat`)

    public func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let trimmedPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedPrompt.isEmpty {
            payload["prompt"] = trimmedPrompt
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
        let parentMeta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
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

    public func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "itemId": itemID,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "get_turn_item",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let itemObj = (root["turnItem"] as? [String: Any]) ?? (root["item"] as? [String: Any]) ?? root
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
        return raw ?? ""
    }

    // MARK: - Thread Agents & Background Work

    public func canStopThreadAgents(environmentID: String) async throws -> Bool {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        guard (try? requireAttachedSocket(for: envID)) != nil else { return false }
        let snap = frames.botSettings.snapshot(for: envID)
        return snap.canOperate(connected: true)
    }

    /// Sends `ClientFrame::StopAgents` (`crates/goat2-contracts/src/stop_agents.rs`) with
    /// typed `targets: Vec<StopAgentTarget>` (`kind: "thread" | "native"` + `expectedRunId`).
    public func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let rawThreadID: String
        let subagentID: String
        switch target {
        case .workflow(let threadID, let subID), .agent(let threadID, let subID):
            rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
            subagentID = subID
        }
        let targets = frames.botSettings.runtimeStore.stopAgentTargets(
            environmentID: envID,
            parentRawThreadID: rawThreadID,
            subagentID: subagentID
        )
        guard !targets.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "That agent is no longer running.")
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "targets": targets,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "stop_agents",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        return AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task { [weak self] in
                guard let self else { continuation.finish(); return }
                do {
                    let envID = try self.resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
                    _ = try self.requireAttachedSocket(for: envID)
                    self.ensureThreadSubscribed(environmentID: envID, rawThreadID: rawThreadID)
                    let dedup = LiveStreamDedupBox<ThreadAgentRoster>()
                    let emitSnapshot: @Sendable () -> Void = { [weak self] in
                        guard let self else { return }
                        let roster = self.buildThreadAgentRoster(environmentID: envID, rawThreadID: rawThreadID)
                        if dedup.acceptIfChanged(roster) {
                            continuation.yield(roster)
                        }
                    }
                    emitSnapshot()
                    async let wsUpdates: Void = {
                        for await _ in NotificationCenter.default.notifications(named: .goatLiveWorkspaceDidChange) {
                            if Task.isCancelled { break }
                            emitSnapshot()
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
                            emitSnapshot()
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
        // Non-final streaming markdown text deltas never change the agent roster or background work items.
        if info["deltaText"] != nil, (info["deltaIsFinal"] as? Bool) == false {
            return false
        }
        if let notifEnv = (info["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !notifEnv.isEmpty,
           notifEnv != environmentID {
            return false
        }
        let notifScoped = (info["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let notifRaw = (info["rawThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            ?? notifScoped.map { HostScopedThreadID.rawThreadID(from: $0) }
        guard let notifRaw, !notifRaw.isEmpty else { return true }
        if notifRaw == rawThreadID { return true }
        // Match remote-prefixed `goat2-remote:<node>:<id>` against inner wire thread ID.
        if rawThreadID.hasPrefix("goat2-remote:") {
            let parts = rawThreadID.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3, String(parts[2]) == notifRaw { return true }
        }
        return false
    }

    private func buildThreadAgentRoster(environmentID: String, rawThreadID: String) -> ThreadAgentRoster {
        let all = frames.liveThreads(environmentID: environmentID)
        let hostName = lock.withLock { pairedMachines[environmentID]?.displayName }
            ?? frames.hostLabel(for: environmentID)
            ?? environmentID
        let parentScoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = all.first(where: { $0.id == parentScoped })
        let runtime = frames.botSettings.runtimeStore
        let activeRunID = runtime.activeRunID(environmentID: environmentID, rawThreadID: rawThreadID)
        let runStatus: AgentRunStatus = (activeRunID != nil || parent?.runState == .running) ? .running : .completed
        let resolvedRunID = activeRunID ?? "run-\(rawThreadID)"
        let runs: [AgentRun] = (parent != nil || activeRunID != nil)
            ? [AgentRun(id: resolvedRunID, status: runStatus, ordinal: 1, startedAt: parent?.updatedAt)]
            : []

        var agents: [AgentSnapshot] = []
        var metadataByAgentID: [String: String] = [:]

        // 1. App-owned child threads whose parent is `rawThreadID`.
        for child in runtime.childThreads(environmentID: environmentID, parentRawThreadID: rawThreadID) {
            agents.append(AgentSnapshot(
                id: child.rawThreadID,
                threadID: rawThreadID,
                runID: child.activeRunID ?? resolvedRunID,
                title: child.title,
                prompt: child.title,
                status: child.status,
                progress: nil,
                result: nil,
                childThreadID: HostScopedThreadID.format(environmentID: environmentID, threadID: child.rawThreadID),
                remoteHost: nil,
                remoteThreadID: nil,
                workflowName: nil,
                isWorkflow: false,
                origin: .appOwned,
                driver: nil,
                nativeTaskID: nil,
                nativeRefStrong: false,
                startedAt: child.updatedAt,
                completedAt: child.status.isTerminal ? child.updatedAt : nil,
                updatedAt: child.updatedAt
            ))
            metadataByAgentID[child.rawThreadID] = hostName
        }

        // 2. Provider-native subagents reported on `thread_reset` / `thread_event`.
        for native in runtime.nativeAgents(environmentID: environmentID, rawThreadID: rawThreadID) {
            agents.append(AgentSnapshot(
                id: native.subagentID,
                threadID: rawThreadID,
                runID: native.runID.isEmpty ? resolvedRunID : native.runID,
                title: native.title,
                prompt: native.task.isEmpty ? native.title : native.task,
                status: native.status,
                progress: nil,
                result: nil,
                childThreadID: nil,
                remoteHost: nil,
                remoteThreadID: nil,
                workflowName: nil,
                isWorkflow: false,
                origin: .providerNative,
                driver: native.driver,
                nativeTaskID: native.subagentID,
                nativeRefStrong: !native.runID.isEmpty,
                startedAt: native.updatedAt,
                completedAt: native.status.isTerminal ? native.updatedAt : nil,
                updatedAt: native.updatedAt
            ))
            metadataByAgentID[native.subagentID] = native.driver
        }

        return ThreadAgentRoster(
            runs: runs,
            agents: agents,
            hostEnvironments: [environmentID: hostName],
            metadataByAgentID: metadataByAgentID,
            workflowGroups: []
        )
    }

    public func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        let target = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID.isEmpty ? nil : environmentID
        )
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "stop_thread",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        return AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task { [weak self] in
                guard let self else { continuation.finish(); return }
                do {
                    let envID = try self.resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
                    _ = try self.requireAttachedSocket(for: envID)
                    self.ensureThreadSubscribed(environmentID: envID, rawThreadID: rawThreadID)
                    let dedup = LiveStreamDedupBox<ThreadBackgroundWork>()
                    let emit: @Sendable () -> Void = { [weak self] in
                        guard let self else { return }
                        let work = self.buildThreadBackgroundWork(environmentID: envID, rawThreadID: rawThreadID)
                        if dedup.acceptIfChanged(work) {
                            continuation.yield(work)
                        }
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

    private func buildThreadBackgroundWork(environmentID: String, rawThreadID: String) -> ThreadBackgroundWork {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = frames.liveThreads(environmentID: environmentID).first(where: { $0.id == scoped })
        let runtime = frames.botSettings.runtimeStore
        let parentBusy = runtime.activeRunID(environmentID: environmentID, rawThreadID: rawThreadID) != nil
            || parent?.runState == .running
        let canOperate = frames.botSettings.snapshot(for: environmentID).canOperate(connected: true)

        var items: [ThreadBackgroundWork.Item] = []
        for child in runtime.childThreads(environmentID: environmentID, parentRawThreadID: rawThreadID) where child.status.isActive {
            items.append(ThreadBackgroundWork.Item(
                taskID: child.rawThreadID,
                kind: .subagent,
                label: child.title,
                description: nil,
                childThreadID: HostScopedThreadID.format(environmentID: environmentID, threadID: child.rawThreadID),
                waiting: child.status == .waiting
            ))
        }
        for native in runtime.nativeAgents(environmentID: environmentID, rawThreadID: rawThreadID) where native.status.isActive {
            items.append(ThreadBackgroundWork.Item(
                taskID: native.subagentID,
                kind: .subagent,
                label: native.title,
                description: native.task.isEmpty ? nil : native.task,
                childThreadID: nil,
                waiting: native.status == .waiting
            ))
        }
        for task in runtime.backgroundTasks(environmentID: environmentID, rawThreadID: rawThreadID) {
            items.append(ThreadBackgroundWork.Item(
                taskID: task.taskID,
                kind: task.kind,
                label: task.label,
                description: task.description,
                childThreadID: nil,
                waiting: task.waiting
            ))
        }
        return ThreadBackgroundWork(
            items: items,
            parentBusy: parentBusy,
            canOperateThread: canOperate,
            delegatesChildStopToParent: true
        )
    }
}

// MARK: - DecisionHistoryClientCalls (Live, CutoverGated, DeferredLive)

extension LiveGoatCoreClient: DecisionHistoryClientCalls {
    public func decisionHistoryItems(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage {
        _ = includeClosed
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        try? bridge.subscribeTopic(
            socketID: socketID,
            environmentID: envID,
            topic: "subscribe_inbox",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["acceptParts": true]),
            cursor: nil
        )
        let inboxItems = frames.liveInboxItems(environmentID: envID)
        let hostName = lock.withLock { pairedMachines[envID]?.displayName }
            ?? frames.hostLabel(for: envID)
            ?? envID
        let capped = Array(inboxItems.prefix(max(1, limit)))
        let mapped: [DecisionHistoryItem] = capped.map { item in
            let options: [DecisionHistoryOption] = (item.decision?.options ?? []).map { opt in
                DecisionHistoryOption(id: opt.id, label: opt.label, consequence: opt.consequence)
            }
            let questions: [DecisionHistoryQuestion] = item.questions.map { q in
                DecisionHistoryQuestion(
                    id: q.id,
                    question: q.question,
                    options: q.options.map {
                        DecisionHistoryQuestionOption(label: $0.label, description: $0.description ?? "", value: $0.value)
                    }
                )
            }
            return DecisionHistoryItem(
                id: item.id,
                environmentID: envID,
                host: hostName,
                title: item.title,
                context: item.summary,
                status: .open,
                requiredProfile: "owner",
                humanRequired: item.kind == .handoff || item.kind == .secret,
                pendingQuestions: questions,
                options: options,
                recommendedOptionID: item.decision?.recommendedOptionID
            )
        }
        return DecisionHistoryPage(
            items: mapped,
            truncated: inboxItems.count > capped.count,
            unavailableHosts: []
        )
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

// MARK: - GoatCoreMcpAppClient (Live, CutoverGated, DeferredLive)

extension LiveGoatCoreClient: GoatCoreMcpAppClient {
    public func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        let resolved = try resolveReadPageTarget(
            threadID: target.threadID,
            machineID: target.environmentID ?? HostScopedThreadID.environmentID(from: target.threadID)
        )
        // `ClientFrame::McpAppRequest { machine: Some(_), .. }` is `LocalUiOnly` on paired phone
        // sockets (`phone_policy.rs:140-145`): route 1-hop directly when paired & online, else fail closed.
        let envID: String
        if let remoteNode = resolved.remoteMachineWire?["nodeId"] as? String, !remoteNode.isEmpty {
            let canDirect = lock.withLock {
                pairedMachines[remoteNode] != nil && socketIDByEnv[remoteNode] != nil && !revokedEnvIDs.contains(remoteNode)
            }
            guard canDirect else {
                throw GoatCoreError.mcpAppRefused(reason: "remote-mcp-app-requires-direct-pairing")
            }
            envID = remoteNode
        } else {
            envID = resolved.transportEnvironmentID
        }
        let normalizedTarget = GoatMcpAppTarget(threadID: resolved.wireThreadID, itemID: target.itemID, environmentID: envID)
        let params = try GoatMcpAppWire.requestParams(normalizedTarget, request)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: GoatMcpAppWire.requestMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        // Unwrap `CommandValue` envelope (`mcpToolInfo`, `mcpCallTool`, `mcpReadResource`) so
        // `ThreadMcpAppBridge` and `ThreadMcpAppRuntime` see top-level `callable`/`readOnly`/`tool`/`contents`.
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            return Data((raw ?? "{}").utf8)
        }
        let unwrappedKey: String? = switch request {
        case .toolInfo: "mcpToolInfo"
        case .callTool: "mcpCallTool"
        case .readResource: "mcpReadResource"
        case .updateModelContext: nil
        }
        if let key = unwrappedKey, let inner = root[key] {
            if let encoded = try? JSONSerialization.data(withJSONObject: inner, options: [.fragmentsAllowed]) {
                return encoded
            }
        }
        return Data((raw ?? "{}").utf8)
    }

    public func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        // Decode `goat2-remote:<nodeId>:<rawThreadId>` into raw `threadId` + `machine` (`P0-19`).
        let resolved = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID ?? HostScopedThreadID.environmentID(from: threadID)
        )
        let envID = resolved.transportEnvironmentID
        var params = GoatMcpAppWire.assetURLParams(threadID: resolved.wireThreadID, attachmentID: attachmentID)
        if let machine = resolved.remoteMachineWire {
            params["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: GoatMcpAppWire.assetURLMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let assetObj = (root["assetUrl"] as? [String: Any]) ?? root
        guard let relativeURL = (assetObj["relativeUrl"] as? String) ?? (assetObj["url"] as? String),
              !relativeURL.isEmpty else {
            throw GoatCoreError.mcpAppRefused(reason: "asset-url-missing")
        }
        let expiresAt: Date = {
            if let ms = LiveGoatCoreClientProjections.uint64Value(assetObj["expiresAt"]), ms > 0 {
                return Date(timeIntervalSince1970: Double(ms) / 1000.0)
            }
            return Date().addingTimeInterval(300)
        }()
        // If host returned an already-reachable http(s) URL, return it directly.
        if let direct = URL(string: relativeURL),
           let scheme = direct.scheme?.lowercased(),
           scheme == "http" || scheme == "https" {
            return GoatMcpAppAssetURL(url: direct, expiresAt: expiresAt)
        }
        // Validate strict `/api/assets/<token>/<name>` path before Pen HTTP fetch (`P1-05`).
        guard Self.isSentAttachmentAssetPath(relativeURL) else {
            throw GoatCoreError.mcpAppRefused(reason: "asset-url-invalid")
        }
        // Over Pen, fetch the asset bytes over Noise HTTP and serve them from the loopback-only
        // `127.0.0.1` HTTP server so `ThreadMcpAppDocument.acceptsAsset` accepts the `http://` URL.
        let httpReq = try makePenHttpRequest(environmentID: envID, method: "GET", path: relativeURL, timeoutMs: 30_000)
        let resp = try await bridge.penHttpFetchData(request: httpReq, maxBytes: 25 * 1024 * 1024)
        guard (200..<300).contains(resp.status) else {
            throw GoatCoreError.mcpAppRefused(reason: "asset-fetch-failed")
        }
        let filename = URL(fileURLWithPath: relativeURL).lastPathComponent
        let contentType = resp.contentType.isEmpty ? "text/html; charset=utf-8" : resp.contentType
        let loopbackURL = try LiveLoopbackAssetServer.shared.register(
            environmentID: envID,
            data: resp.data,
            contentType: contentType,
            filename: filename.isEmpty ? "\(attachmentID).html" : filename,
            expiresAt: expiresAt
        )
        return GoatMcpAppAssetURL(url: loopbackURL, expiresAt: expiresAt)
    }

    public func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        let resolved = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID ?? HostScopedThreadID.environmentID(from: threadID)
        )
        let envID = resolved.transportEnvironmentID
        var params = GoatMcpAppWire.turnItemParams(threadID: resolved.wireThreadID, itemID: itemID, runID: runID)
        if let machine = resolved.remoteMachineWire {
            params["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: GoatMcpAppWire.turnItemMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let itemObj = (root["turnItem"] as? [String: Any]) ?? (root["item"] as? [String: Any]) ?? root
        let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
        // `TurnItemBody::DynamicTool` uses `"input"` and `"output"` (`crates/goat2-contracts/src/turn_item/body.rs:175-207`).
        let rawArgs = bodyObj["input"] ?? itemObj["input"] ?? bodyObj["arguments"] ?? itemObj["arguments"]
        let rawResult = bodyObj["output"] ?? itemObj["output"] ?? bodyObj["result"] ?? itemObj["result"]
        let argsData: Data? = rawArgs.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .fragmentsAllowed) }
        let resData: Data? = rawResult.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .fragmentsAllowed) }
        return GoatMcpAppToolCall(arguments: argsData, result: resData)
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreMcpAppClient {
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        guard let mcp = resolveForPenPairing() as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppRequest")
        }
        return try await mcp.mcpAppRequest(target, request)
    }

    func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        guard let mcp = resolveForPenPairing() as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppAssetURL")
        }
        return try await mcp.mcpAppAssetURL(threadID: threadID, environmentID: environmentID, attachmentID: attachmentID)
    }

    func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        guard let mcp = resolveForPenPairing() as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppToolCall")
        }
        return try await mcp.mcpAppToolCall(threadID: threadID, environmentID: environmentID, itemID: itemID, runID: runID)
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreMcpAppClient {
    public func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        try await ensureCutoverAllowed(operation: "running MCP app request")
        guard let mcp = underlying as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppRequest")
        }
        return try await mcp.mcpAppRequest(target, request)
    }

    public func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        try await ensureCutoverAllowed(operation: "loading MCP app asset")
        guard let mcp = underlying as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppAssetURL")
        }
        return try await mcp.mcpAppAssetURL(threadID: threadID, environmentID: environmentID, attachmentID: attachmentID)
    }

    public func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        try await ensureCutoverAllowed(operation: "loading MCP app tool call")
        guard let mcp = underlying as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppToolCall")
        }
        return try await mcp.mcpAppToolCall(threadID: threadID, environmentID: environmentID, itemID: itemID, runID: runID)
    }
}

// MARK: - GoatThreadBoardProviding (Live, CutoverGated, DeferredLive)

/// Live Thread Board transport backed by canonical `board_action` (`BoardWsAction`),
/// `subscribe_board` (`reqId` without `clientRequestId`), and `HostFrame::BoardUpdate` push frames,
/// with strict per-board host isolation.
public final class LiveThreadBoardService: ThreadBoardServiceProtocol, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
        let live = try await mobileLiveClient(client)
        let (envID, rawThreadID) = try live.resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)

        // 1. Discover the thread's board via `board_action { action: { action: "list_for_thread", threadId } }`.
        let listParams = LiveGoatCoreClientProjections.encodeJSON([
            "action": [
                "action": "list_for_thread",
                "threadId": rawThreadID,
            ],
        ])
        let listRaw = try await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: listParams,
            clientRequestID: UUID().uuidString
        )
        let listRoot = LiveGoatCoreClientProjections.parseJSONObject(listRaw) ?? [:]
        let listActionObj = (listRoot["boardAction"] as? [String: Any]) ?? listRoot
        let listResultObj = (listActionObj["result"] as? [String: Any]) ?? listActionObj
        let listedBoards = (listResultObj["boards"] as? [[String: Any]]) ?? []
        let firstBoardEntry = listedBoards.first
        let summaryObj = firstBoardEntry?["summary"] as? [String: Any]
        let discoveredBoardID = (summaryObj?["boardId"] as? String)
            ?? live.frames.botSettings.boardEvents.cachedBoardID(environmentID: envID, rawThreadID: rawThreadID)
            ?? "brd_\(rawThreadID)"

        live.frames.botSettings.boardEvents.recordBoardMapping(
            environmentID: envID,
            boardID: discoveredBoardID,
            rawThreadID: rawThreadID
        )
        wireBoardBrokerLifecycleCallbacks(live: live)

        // 2. Subscribe to `board_update` frames via `subscribe_board` (takes `reqId` ONLY, NO `clientRequestId`, NO `subId`).
        let subParams = LiveGoatCoreClientProjections.encodeJSON([
            "boardId": discoveredBoardID,
            "v2": true,
        ])
        let subRaw = try? await live.performCanonicalRPC(
            environmentID: envID,
            method: "subscribe_board",
            paramsJSON: subParams,
            clientRequestID: nil
        )
        let subRoot = LiveGoatCoreClientProjections.parseJSONObject(subRaw)
        let subSummary = ((subRoot?["boardSubscription"] as? [String: Any])?["summary"] as? [String: Any]) ?? summaryObj

        let loaded = await loadFullBoardSnapshot(
            live: live,
            environmentID: envID,
            boardID: discoveredBoardID,
            threadID: threadID,
            summaryObj: subSummary
        )
        live.frames.botSettings.boardEvents.recordSnapshot(environmentID: envID, snapshot: loaded.snapshot)
        return loaded.snapshot
    }

    private func wireBoardBrokerLifecycleCallbacks(live: LiveGoatCoreClient) {
        let broker = live.frames.botSettings.boardEvents
        broker.setLifecycleCallbacks(
            onResyncNeeded: { [weak live] envID, boardID in
                guard let live else { return }
                Task.detached(priority: .userInitiated) {
                    let existing = live.frames.botSettings.boardEvents.cachedSnapshot(environmentID: envID, boardID: boardID)
                    let threadID = existing?.threadID ?? ""
                    let refreshed = await Self.loadFullBoardSnapshotStatic(
                        live: live,
                        environmentID: envID,
                        boardID: boardID,
                        threadID: threadID,
                        fallbackTitle: existing?.title ?? "Thread board"
                    )
                    live.frames.botSettings.boardEvents.recordSnapshot(environmentID: envID, snapshot: refreshed.snapshot)
                    // Rust `watch_board` / `service.read` rejects `afterSeq` without `epoch` (`ops.rs:592-596`).
                    var subPayload: [String: Any] = [
                        "boardId": boardID,
                        "v2": true,
                    ]
                    if let epoch = refreshed.epoch, !epoch.isEmpty {
                        subPayload["epoch"] = epoch
                        subPayload["afterSeq"] = refreshed.snapshot.highWaterSeq
                    }
                    _ = try? await live.performCanonicalRPC(
                        environmentID: envID,
                        method: "subscribe_board",
                        paramsJSON: LiveGoatCoreClientProjections.encodeJSON(subPayload),
                        clientRequestID: nil
                    )
                }
            },
            onLastSubscriberRemoved: { [weak live] envID, boardID in
                guard let live else { return }
                Task.detached(priority: .utility) {
                    // `closed_unsubscribe_board` takes `reqId` + `boardId` (NO `clientRequestId`).
                    _ = try? await live.performCanonicalRPC(
                        environmentID: envID,
                        method: "unsubscribe_board",
                        paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["boardId": boardID]),
                        clientRequestID: nil
                    )
                }
            }
        )
    }

    private func loadFullBoardSnapshot(
        live: LiveGoatCoreClient,
        environmentID envID: String,
        boardID discoveredBoardID: String,
        threadID: String,
        summaryObj: [String: Any]?
    ) async -> (snapshot: ThreadBoardSnapshot, epoch: String?) {
        let fallbackTitle = (summaryObj?["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Thread board"
        let initialHW = LiveGoatCoreClientProjections.uint64Value(summaryObj?["highWater"]).map(Int.init) ?? 0
        return await Self.loadFullBoardSnapshotStatic(
            live: live,
            environmentID: envID,
            boardID: discoveredBoardID,
            threadID: threadID,
            fallbackTitle: fallbackTitle,
            initialHighWater: initialHW
        )
    }

    private static func loadFullBoardSnapshotStatic(
        live: LiveGoatCoreClient,
        environmentID envID: String,
        boardID discoveredBoardID: String,
        threadID: String,
        fallbackTitle: String,
        initialHighWater: Int = 0
    ) async -> (snapshot: ThreadBoardSnapshot, epoch: String?) {
        // 1. Read members first so BoardPrincipal.member events can resolve member aliases.
        var members: [ThreadBoardMember] = []
        var channels: [String] = ["main"]
        if let membersRaw = try? await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "action": [
                    "action": "members",
                    "input": ["boardId": discoveredBoardID],
                ],
            ]),
            clientRequestID: UUID().uuidString
        ),
           let membersRoot = LiveGoatCoreClientProjections.parseJSONObject(membersRaw) {
            let actionRes = (membersRoot["boardAction"] as? [String: Any]) ?? membersRoot
            let resultObj = (actionRes["result"] as? [String: Any]) ?? actionRes
            let rawMembers = (resultObj["members"] as? [[String: Any]]) ?? []
            members = rawMembers.compactMap(Self.parseBoardMember)
            if let rawChannels = resultObj["channels"] as? [[String: Any]] {
                let names = rawChannels.compactMap { $0["name"] as? String }.filter { !$0.isEmpty }
                if !names.isEmpty { channels = names }
            }
        }
        let membersByID = Dictionary(uniqueKeysWithValues: members.map { ($0.id, $0) })

        // 2. Read events, `epoch`, and `resolvedReceipts` (`BoardReadResult`, `P0-12`).
        var posts: [ThreadBoardPost] = []
        var highWater = initialHighWater
        var boardEpoch: String?
        if let readRaw = try? await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "action": [
                    "action": "read",
                    "input": ["boardId": discoveredBoardID],
                ],
            ]),
            clientRequestID: UUID().uuidString
        ),
           let readRoot = LiveGoatCoreClientProjections.parseJSONObject(readRaw) {
            let actionRes = (readRoot["boardAction"] as? [String: Any]) ?? readRoot
            let resultObj = (actionRes["result"] as? [String: Any]) ?? actionRes
            if let ep = (resultObj["epoch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !ep.isEmpty {
                boardEpoch = ep
            }
            let rawReceipts = (resultObj["resolvedReceipts"] as? [[String: Any]]) ?? []
            let resolvedEventIDs = Set(rawReceipts.compactMap { receipt -> String? in
                guard let evID = receipt["eventId"] as? String, !evID.isEmpty else { return nil }
                if let state = (receipt["state"] as? String)?.lowercased(), state != "resolved" {
                    return nil
                }
                return evID
            })
            let rawEvents = (resultObj["events"] as? [[String: Any]]) ?? []
            posts = rawEvents.compactMap {
                Self.parseBoardEvent($0, membersByID: membersByID, resolvedEventIDs: resolvedEventIDs)
            }
            if let hw = LiveGoatCoreClientProjections.uint64Value(resultObj["highWater"]).map(Int.init) {
                highWater = max(highWater, hw)
            }
        }

        // 3. Read declarative board plan (`board_action { action: "plan_read" }`, `P1-19`).
        var goal: ThreadBoardGoal?
        var outcomes: [ThreadBoardOutcome] = []
        if let planRaw = try? await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "action": [
                    "action": "plan_read",
                    "input": ["boardId": discoveredBoardID],
                ],
            ]),
            clientRequestID: UUID().uuidString
        ),
           let planRoot = LiveGoatCoreClientProjections.parseJSONObject(planRaw) {
            let actionRes = (planRoot["boardAction"] as? [String: Any]) ?? planRoot
            let resultObj = (actionRes["result"] as? [String: Any]) ?? actionRes
            if let planObj = (resultObj["plan"] as? [String: Any]) {
                let parsed = Self.parseBoardPlan(planObj)
                goal = parsed.goal
                outcomes = parsed.outcomes
            }
        }

        let snapshot = ThreadBoardSnapshot(
            boardID: discoveredBoardID,
            threadID: threadID,
            title: fallbackTitle,
            goal: goal,
            outcomes: outcomes,
            members: members,
            posts: posts,
            channels: channels,
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: max(highWater, posts.map(\.seq).max() ?? 0)
        )
        return (snapshot, boardEpoch)
    }

    public func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        guard let envID = live.frames.botSettings.boardEvents.environmentID(forBoardID: boardID) else {
            throw GoatCoreError.rpcFailure(message: "Board '\(boardID)' is not bound to an active host; reload the board first.")
        }
        let wireKind: String = switch draft.kind {
        case .update: "progress"
        case .question: "ask"
        case .urgent: "emergency"
        case .instruction: "instruction"
        case .answer: "answer"
        case .done: "done"
        }
        var input: [String: Any] = [
            "boardId": boardID,
            "kind": wireKind,
            "text": draft.body,
            "urgent": draft.isUrgent || draft.kind == .urgent,
            "clientRequestId": clientRequestID,
            "channel": draft.channel.isEmpty ? "main" : draft.channel,
        ]
        if let target = draft.targetMemberID, !target.isEmpty {
            input["to"] = [target]
        } else {
            input["broadcast"] = true
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "action": [
                "action": "post",
                "input": input,
            ],
        ])
        let raw = try await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: params,
            clientRequestID: clientRequestID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let actionRes = (root["boardAction"] as? [String: Any]) ?? root
        let resultObj = (actionRes["result"] as? [String: Any]) ?? actionRes
        let eventObj = (resultObj["event"] as? [String: Any]) ?? resultObj
        if let parsed = Self.parseBoardEvent(eventObj) {
            return parsed
        }
        return ThreadBoardPost(
            id: (eventObj["eventId"] as? String) ?? (eventObj["id"] as? String) ?? UUID().uuidString,
            seq: (eventObj["seq"] as? Int) ?? 1,
            authorID: (eventObj["authorMemberId"] as? String) ?? "owner",
            authorName: (eventObj["authorAlias"] as? String) ?? "You",
            kind: draft.kind,
            body: draft.body,
            channel: draft.channel.isEmpty ? "main" : draft.channel,
            isUrgent: draft.isUrgent || draft.kind == .urgent
        )
    }

    public func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        guard let envID = live.frames.botSettings.boardEvents.environmentID(forBoardID: boardID) else {
            throw GoatCoreError.rpcFailure(message: "Board '\(boardID)' is not bound to an active host; reload the board first.")
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "action": [
                "action": "ack",
                "input": [
                    "boardId": boardID,
                    "eventId": postID,
                    "state": "resolved",
                ],
            ],
        ])
        _ = try await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        if let existing = live.frames.botSettings.boardEvents
            .cachedSnapshot(environmentID: envID, boardID: boardID)?
            .posts.first(where: { $0.id == postID }) {
            return existing.resolving()
        }
        return ThreadBoardPost(
            id: postID,
            seq: 0,
            authorID: "owner",
            authorName: "Resolved",
            kind: .update,
            body: "",
            isResolved: true
        )
    }

    public func markRead(boardID: String, seq: Int) async throws {
        // `BoardWsAction` (`crates/goat2-contracts/src/board_ws.rs`) has no `mark_read` variant;
        // read watermarks are tracked locally on the mobile client without sending an invalid frame.
        _ = (boardID, seq)
    }

    public func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate> {
        guard let live = try? await mobileLiveClient(client),
              let envID = live.frames.botSettings.boardEvents.environmentID(forBoardID: boardID) else {
            return AsyncStream { $0.finish() }
        }
        wireBoardBrokerLifecycleCallbacks(live: live)
        return live.frames.botSettings.boardEvents.subscribe(environmentID: envID, boardID: boardID)
    }

    static func parseBoardPlan(_ planObj: [String: Any]) -> (goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome]) {
        let goal: ThreadBoardGoal? = (planObj["goal"] as? [String: Any]).flatMap { g in
            let title = (g["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let line = (g["line"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? (g["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? ""
            guard !title.isEmpty || !line.isEmpty else { return nil }
            return ThreadBoardGoal(title: title, summary: line)
        }
        let rawOutcomes = (planObj["outcomes"] as? [[String: Any]]) ?? []
        let outcomes: [ThreadBoardOutcome] = rawOutcomes.compactMap { o in
            guard let id = (o["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty,
                  let text = (o["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
                return nil
            }
            return ThreadBoardOutcome(
                id: id,
                text: text,
                status: .waiting,
                channel: (o["channel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            )
        }
        return (goal, outcomes)
    }

    static func parseBoardEvent(
        _ ev: [String: Any],
        membersByID: [String: ThreadBoardMember] = [:],
        resolvedEventIDs: Set<String> = []
    ) -> ThreadBoardPost? {
        guard let id = (ev["eventId"] as? String) ?? (ev["id"] as? String), !id.isEmpty else {
            return nil
        }
        let rawKind = ((ev["kind"] as? String) ?? "progress").lowercased()
        let kind: ThreadBoardPostKind = switch rawKind {
        case "ask", "question", "decision_ref": .question
        case "emergency", "urgent", "blocked": .urgent
        case "instruction": .instruction
        case "answer": .answer
        case "done": .done
        default: .update
        }
        let seq = LiveGoatCoreClientProjections.uint64Value(ev["seq"]).map(Int.init) ?? (ev["seq"] as? Int) ?? 0
        // Decode tagged `BoardPrincipal` (`{"kind":"person"}`, `{"kind":"system"}`, `{"kind":"member","memberId":...}`) (`P0-12`).
        let authorID: String
        let authorName: String
        var isAuthorDepartedOrDone = false
        if let authorObj = ev["author"] as? [String: Any],
           let principalKind = (authorObj["kind"] as? String)?.lowercased() {
            switch principalKind {
            case "person":
                authorID = "person"
                authorName = "You"
            case "system":
                authorID = "system"
                authorName = "System"
            case "member":
                let memberID = (authorObj["memberId"] as? String) ?? "member"
                authorID = memberID
                if let member = membersByID[memberID] {
                    authorName = member.displayName
                    isAuthorDepartedOrDone = !member.isActive || member.status == .done || member.status == .departed
                } else {
                    authorName = memberID
                }
            default:
                authorID = principalKind
                authorName = principalKind
            }
        } else {
            authorID = (ev["authorMemberId"] as? String) ?? (ev["from"] as? String) ?? (rawKind == "system" ? "system" : "agent")
            if let member = membersByID[authorID] {
                authorName = member.displayName
                isAuthorDepartedOrDone = !member.isActive || member.status == .done || member.status == .departed
            } else {
                authorName = (ev["authorAlias"] as? String) ?? (rawKind == "system" ? "System" : authorID)
            }
        }
        let isResolved = resolvedEventIDs.contains(id) || (ev["resolved"] as? Bool) == true
        let isExternalUntrusted = ((ev["provenance"] as? [String: Any])?["kind"] as? String)?.lowercased() == "untrusted_data"
        return ThreadBoardPost(
            id: id,
            seq: seq,
            authorID: authorID,
            authorName: authorName,
            kind: kind,
            body: (ev["text"] as? String) ?? (ev["body"] as? String) ?? "",
            channel: (ev["channel"] as? String) ?? "main",
            isUrgent: (ev["urgent"] as? Bool) ?? (kind == .urgent),
            isResolved: isResolved,
            isAuthorDepartedOrDone: isAuthorDepartedOrDone,
            isExternalUntrusted: isExternalUntrusted
        )
    }

    static func parseBoardMember(_ obj: [String: Any]) -> ThreadBoardMember? {
        guard let id = (obj["memberId"] as? String) ?? (obj["id"] as? String), !id.isEmpty else {
            return nil
        }
        let alias = (obj["alias"] as? String) ?? id
        // Rust `BoardMembership` carries `active: bool` and `muted: bool` (NO `leftAt`) (`P0-12`).
        let isActive = (obj["active"] as? Bool) ?? ((obj["leftAt"] == nil) || (obj["leftAt"] is NSNull))
        let isMuted = (obj["muted"] as? Bool) ?? false
        let rawStatus = ((obj["status"] as? String) ?? "waiting").lowercased()
        let status: ThreadBoardMemberStatus
        if !isActive {
            status = .departed
        } else if isMuted {
            status = .muted
        } else {
            switch rawStatus {
            case "working": status = .working
            case "done": status = .done
            case "muted": status = .muted
            default: status = .waiting
            }
        }
        return ThreadBoardMember(
            id: id,
            alias: alias,
            threadTitle: obj["threadTitle"] as? String,
            hostName: obj["hostName"] as? String,
            status: status,
            isActive: isActive,
            lastReadSeq: LiveGoatCoreClientProjections.uint64Value(obj["lastReadSeq"]).map(Int.init) ?? 0
        )
    }
}

extension LiveGoatCoreClient: GoatThreadBoardProviding {
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol {
        LiveThreadBoardService(client: self)
    }
}

extension DeferredLiveGoatCoreClient: GoatThreadBoardProviding {
    func makeThreadBoardService() -> any ThreadBoardServiceProtocol {
        LiveThreadBoardService(client: self)
    }
}

extension CutoverGatedGoatCoreClient: GoatThreadBoardProviding {
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol {
        LiveThreadBoardService(client: self)
    }
}

// MARK: - ThreadSessionActionsClient (fork_thread, clear_session, edit_queued)

extension LiveGoatCoreClient: ThreadSessionActionsClient {
    public var supportsThreadSessionActions: Bool { true }

    public func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty {
            payload["runId"] = runID
        }
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
            payload["title"] = title
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "fork_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let forkedObj = (root["forkedThread"] as? [String: Any])
            ?? (root["thread"] as? [String: Any])
            ?? root
        let forkedRawID = (forkedObj["threadId"] as? String)
            ?? (forkedObj["id"] as? String)
            ?? (root["threadId"] as? String)
            ?? UUID().uuidString
        let remoteNode = (target.remoteMachineWire?["nodeId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let isRemoteFork = (remoteNode?.isEmpty == false)
        let returnedRawID = isRemoteFork ? "goat2-remote:\(remoteNode!):\(forkedRawID)" : forkedRawID
        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: returnedRawID)
        if let remoteNode, !remoteNode.isEmpty {
            let peerScopedID = HostScopedThreadID.format(environmentID: remoteNode, threadID: forkedRawID)
            if let existing = frames.liveThreads().first(where: { $0.id == peerScopedID || $0.id == scopedID }) {
                return existing
            }
        } else if let existing = frames.liveThreads(environmentID: envID).first(where: { $0.id == scopedID }) {
            return existing
        }
        let remoteName = (target.remoteMachineWire?["name"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let machineName: String = if let remoteNode, !remoteNode.isEmpty {
            (remoteName?.isEmpty == false ? remoteName! : remoteNode)
        } else {
            lock.withLock { pairedMachines[envID]?.displayName } ?? frames.hostLabel(for: envID) ?? envID
        }
        let parentMeta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        let projectTitle = parentMeta?.projectID.flatMap { pid in
            frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == pid })?.title
        } ?? ""
        return ThreadSummary(
            id: scopedID,
            title: (forkedObj["title"] as? String) ?? title ?? "Forked thread",
            projectName: projectTitle,
            machineName: machineName,
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: envID,
            projectID: parentMeta?.projectID ?? "",
            updatedAt: Date()
        )
    }

    public func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard target.remoteMachineWire == nil else {
            throw GoatCoreError.rpcFailure(message: "Clearing a session is only supported on the local paired host.")
        }
        let envID = target.transportEnvironmentID
        let payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "reason": "user_clear",
        ]
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "clear_session",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        historyPages.clearThread(target.cacheScopedID)
        return try await loadThreadDetail(threadID: threadID, machineID: envID)
    }

    public func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        let trimmed = newText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Queued message text cannot be empty.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        let wireThreadID = target.wireThreadID
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let isConnected = lock.withLock { socketIDByEnv[envID] != nil }

        // Check both in-memory tracking and SQLite outbox (persisted across app restarts).
        let tracked = lock.withLock { outboxScopeByEntryID[entryID] }
        let persistedRecord: NativeOutboxEntryRecord? = {
            var records = (try? bridge.listOutbox(environmentID: envID, scopeID: wireThreadID)) ?? []
            if wireThreadID != rawThreadID {
                records.append(contentsOf: (try? bridge.listOutbox(environmentID: envID, scopeID: rawThreadID)) ?? [])
            }
            return records.first(where: { $0.entryID == entryID })
        }()
        let isLocalOutboxEntry = persistedRecord != nil || tracked != nil || entryID.hasPrefix("outbox-")

        if isLocalOutboxEntry {
            guard persistedRecord != nil || tracked != nil else {
                throw GoatCoreError.rpcFailure(message: "That queued message is no longer pending.")
            }
            let preservedPaths = Self.localOutboxAttachmentPaths(for: entryID)
            if (persistedRecord?.attachmentPathCount ?? 0) > 0, preservedPaths.isEmpty {
                throw GoatCoreError.rpcFailure(
                    message: "Queued messages with attachments cannot be edited after restart. Cancel and resend instead."
                )
            }
            let basePayloadJSON = tracked?.payloadJSON ?? persistedRecord?.payloadJSON
            var updatedPayload: [String: Any] = basePayloadJSON
                .flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
                ?? [
                    "threadId": wireThreadID,
                    "mode": "followup",
                ]
            updatedPayload["text"] = trimmed
            if let machine = target.remoteMachineWire {
                updatedPayload["machine"] = machine
            }
            let updatedJSON = LiveGoatCoreClientProjections.encodeJSON(updatedPayload)
            let scopeID = tracked?.threadID ?? persistedRecord?.scopeID ?? wireThreadID
            let clientRequestID = tracked?.clientRequestID ?? persistedRecord?.clientRequestID ?? UUID().uuidString
            _ = try bridge.cancelOutbox(entryID: entryID)
            _ = try bridge.enqueueOutbox(
                entryID: entryID,
                clientRequestID: clientRequestID,
                environmentID: envID,
                scopeID: scopeID,
                kind: .threadMessage,
                payloadJSON: updatedJSON,
                attachmentPaths: preservedPaths
            )
            lock.withLock {
                outboxScopeByEntryID[entryID] = (
                    environmentID: envID,
                    threadID: scopeID,
                    clientRequestID: clientRequestID,
                    payloadJSON: updatedJSON
                )
            }
            Self.recordLocalOutboxAttachmentPaths(preservedPaths, for: entryID)
            // Only forward `edit_queued` to the host for host-known IDs (local `outbox-*` rows have not
            // been assigned a server `inputId` yet and would be rejected with `not_found`).
            if isConnected, !entryID.hasPrefix("outbox-") {
                var rpcPayload: [String: Any] = [
                    "threadId": wireThreadID,
                    "inputId": entryID,
                    "text": trimmed,
                ]
                if let machine = target.remoteMachineWire {
                    rpcPayload["machine"] = machine
                }
                _ = try await performCanonicalRPC(
                    environmentID: envID,
                    method: "edit_queued",
                    paramsJSON: LiveGoatCoreClientProjections.encodeJSON(rpcPayload),
                    clientRequestID: UUID().uuidString
                )
            }
            notifyPendingOutboxChanged(environmentID: envID, threadID: scopeID, isNewThreadCreation: false)
            let createdAt: Date = {
                if let ms = persistedRecord?.createdAtMs, ms > 0 {
                    return Date(timeIntervalSince1970: Double(ms) / 1000.0)
                }
                return Date()
            }()
            return OutboxMessageEntry(
                id: entryID,
                threadID: target.cacheScopedID,
                text: trimmed,
                attachments: LiveGoatCoreClientProjections.decodeOutboxAttachments(updatedPayload["attachments"]),
                createdAt: createdAt,
                status: .queued
            )
        }

        // Host-queued entry (`inputId` owned by the host thread actor): requires an active connection.
        guard isConnected else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        var rpcPayload: [String: Any] = [
            "threadId": wireThreadID,
            "inputId": entryID,
            "text": trimmed,
        ]
        if let machine = target.remoteMachineWire {
            rpcPayload["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "edit_queued",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(rpcPayload),
            clientRequestID: UUID().uuidString
        )
        notifyPendingOutboxChanged(environmentID: envID, threadID: wireThreadID, isNewThreadCreation: false)
        return OutboxMessageEntry(
            id: entryID,
            threadID: target.cacheScopedID,
            text: trimmed,
            attachments: [],
            createdAt: Date(),
            status: .queued
        )
    }
}

extension CutoverGatedGoatCoreClient: ThreadSessionActionsClient {
    public var supportsThreadSessionActions: Bool { true }

    public func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        try await gated("forking thread") { underlying in
            guard let actions = underlying as? any ThreadSessionActionsClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "forkThread")
            }
            return try await actions.forkThread(threadID: threadID, runID: runID, title: title)
        }
    }

    public func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        try await gated("clearing thread session") { underlying in
            guard let actions = underlying as? any ThreadSessionActionsClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "clearThreadSession")
            }
            return try await actions.clearThreadSession(threadID: threadID)
        }
    }

    public func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        try await gated("editing queued message") { underlying in
            guard let actions = underlying as? any ThreadSessionActionsClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "editQueuedMessage")
            }
            return try await actions.editQueuedMessage(threadID: threadID, entryID: entryID, newText: newText)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadSessionActionsClient {
    var supportsThreadSessionActions: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadSessionActionsClient)?.supportsThreadSessionActions ?? false
    }

    func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        guard let actions = resolveForPenPairing() as? any ThreadSessionActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "forkThread")
        }
        return try await actions.forkThread(threadID: threadID, runID: runID, title: title)
    }

    func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        guard let actions = resolveForPenPairing() as? any ThreadSessionActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "clearThreadSession")
        }
        return try await actions.clearThreadSession(threadID: threadID)
    }

    func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        guard let actions = resolveForPenPairing() as? any ThreadSessionActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "editQueuedMessage")
        }
        return try await actions.editQueuedMessage(threadID: threadID, entryID: entryID, newText: newText)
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

// MARK: - PAR-07 Thread Worktree, Goal & Queue Control RPCs (`GoatThreadOpsControlClientProtocol`)

extension LiveGoatCoreClient: GoatThreadOpsControlClientProtocol {
    public func controlThreadGoal(
        threadID: String,
        action: ThreadGoalControlAction
    ) async throws -> ThreadGoalControlResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "action": action.rawValue,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "goal_control",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let resultObj = (root["goalControl"] as? [String: Any]) ?? root
        let cleared = (resultObj["cleared"] as? Bool) ?? (action == .clear)
        let goalObj = resultObj["goal"] as? [String: Any]
        let goal: ThreadProviderGoalSnapshot? = goalObj.map { obj in
            ThreadProviderGoalSnapshot(
                objective: (obj["objective"] as? String) ?? "",
                status: (obj["status"] as? String) ?? action.rawValue,
                tokensUsed: LiveGoatCoreClientProjections.uint64Value(obj["tokensUsed"]),
                tokenBudget: LiveGoatCoreClientProjections.uint64Value(obj["tokenBudget"]),
                timeUsedSeconds: LiveGoatCoreClientProjections.uint64Value(obj["timeUsedSeconds"]),
                checks: LiveGoatCoreClientProjections.uint64Value(obj["checks"]),
                lastCheck: obj["lastCheck"] as? String
            )
        }
        return ThreadGoalControlResult(goal: goal, cleared: cleared)
    }

    public func controlThreadPersistence(
        threadID: String,
        action: ThreadPersistenceControlAction,
        expectedRunID: String
    ) async throws -> ThreadPersistenceControlResult {
        let trimmedRunID = expectedRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Expected run ID cannot be empty for persistence_control.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "action": action.rawValue,
            "expectedRunId": trimmedRunID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "persistence_control",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return ThreadPersistenceControlResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            runID: (root["runId"] as? String) ?? trimmedRunID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func mergeBackThread(
        threadID: String,
        targetThreadID: String,
        runID: String? = nil
    ) async throws -> ThreadMergeBackResult {
        let trimmedTarget = Self.unwrapWireThreadID(targetThreadID)
        guard !trimmedTarget.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Target thread ID cannot be empty for merge_back.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "targetThreadId": trimmedTarget,
        ]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty {
            payload["runId"] = runID
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "merge_back",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return ThreadMergeBackResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            targetThreadID: trimmedTarget,
            runID: (root["runId"] as? String) ?? runID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func restoreThreadWorkspace(
        threadID: String,
        mode: ThreadWorkspaceRestoreMode
    ) async throws -> ThreadWorkspaceRestoreResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "mode": mode.rawValue,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "restore_thread_workspace",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let restoreObj = (root["threadWorkspaceRestore"] as? [String: Any]) ?? root
        return ThreadWorkspaceRestoreResult(
            threadID: (restoreObj["threadId"] as? String) ?? target.wireThreadID,
            worktreePath: (restoreObj["worktreePath"] as? String) ?? "",
            branch: (restoreObj["branch"] as? String) ?? "",
            headSHA: (restoreObj["headSha"] as? String) ?? "",
            restoredFrom: (restoreObj["restoredFrom"] as? String) ?? mode.rawValue,
            setupScript: (restoreObj["setupScript"] as? String) ?? "none",
            startedFrom: restoreObj["startedFrom"] as? String
        )
    }

    public func changeThreadWorkspace(
        threadID: String,
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: ThreadWorkspaceExpectation = .omit,
        expectedBranch: ThreadWorkspaceExpectation = .omit
    ) async throws -> ThreadWorkspaceChangeResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "workspaceStrategy": try strategy.wireObject(),
        ]
        switch expectedWorktreePath {
        case .omit: break
        case .expectNull: payload["expectedWorktreePath"] = NSNull()
        case .expectValue(let value): payload["expectedWorktreePath"] = value
        }
        switch expectedBranch {
        case .omit: break
        case .expectNull: payload["expectedBranch"] = NSNull()
        case .expectValue(let value): payload["expectedBranch"] = value
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "change_thread_workspace",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return ThreadWorkspaceChangeResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func reorderQueuedMessages(
        threadID: String,
        inputIDs: [String],
        expectedQueueRevision: UInt64? = nil
    ) async throws -> ThreadQueueStateSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "inputIds": inputIDs,
        ]
        if let expectedQueueRevision {
            payload["expectedQueueRevision"] = expectedQueueRevision
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "reorder_queued",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseQueueStateSnapshot(
            from: (root["queueState"] as? [String: Any]) ?? root,
            fallbackThreadID: target.wireThreadID
        )
    }

    public func promoteQueuedToSteer(
        threadID: String,
        inputID: String
    ) async throws -> ThreadPromoteToSteerResult {
        let trimmedInput = inputID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedInput.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Queued input ID cannot be empty for promote_to_steer.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "inputId": trimmedInput,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "promote_to_steer",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let queueState = (root["queueState"] as? [String: Any]).map {
            Self.parseQueueStateSnapshot(from: $0, fallbackThreadID: target.wireThreadID)
        }
        return ThreadPromoteToSteerResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            inputID: (root["inputId"] as? String) ?? trimmedInput,
            accepted: (root["accepted"] as? Bool) ?? true,
            queueState: queueState
        )
    }

    public func stopHeldTurn(
        threadID: String,
        nativeTurnID: String
    ) async throws -> ThreadStopHeldTurnOutcome {
        let trimmedTurnID = nativeTurnID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTurnID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Native turn ID cannot be empty for stop_held_turn.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "nativeTurnId": trimmedTurnID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "stop_held_turn",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let rawOutcome = ((root["stopHeldTurnOutcome"] as? String) ?? (root["outcome"] as? String) ?? "none").lowercased()
        return ThreadStopHeldTurnOutcome(rawValue: rawOutcome) ?? .none
    }

    public func revertThreadCheckpoint(
        threadID: String,
        turn: Int? = nil,
        restoreFiles: Bool,
        undo: Bool? = nil
    ) async throws -> ThreadCheckpointRevertResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "restoreFiles": restoreFiles,
        ]
        if let turn {
            guard turn >= 0 else {
                throw GoatCoreError.rpcFailure(message: "Checkpoint turn must be non-negative.")
            }
            payload["turn"] = turn
        }
        if let undo {
            payload["undo"] = undo
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "revert_checkpoint",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let revObj = (root["checkpointRevert"] as? [String: Any]) ?? root
        return ThreadCheckpointRevertResult(
            threadID: (revObj["threadId"] as? String) ?? target.wireThreadID,
            revertedToTurn: LiveGoatCoreClientProjections.uint64Value(revObj["revertedToTurn"]).map(Int.init) ?? turn,
            restoredFiles: (revObj["restoredFiles"] as? Bool) ?? restoreFiles,
            restoredCommit: revObj["restoredCommit"] as? String,
            undoAvailable: (revObj["undoAvailable"] as? Bool) ?? false
        )
    }

    public func approveWorktreeScript(
        threadID: String,
        expectedRunID: String,
        expectedDigest: String
    ) async throws -> ThreadApproveWorktreeScriptResult {
        let trimmedRunID = expectedRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedDigest = expectedDigest.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmedRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Expected run ID cannot be empty for approve_worktree_script.")
        }
        guard trimmedDigest.count == 64,
              trimmedDigest.unicodeScalars.allSatisfy({ ("0"..."9").contains($0) || ("a"..."f").contains($0) }) else {
            throw GoatCoreError.rpcFailure(message: "Expected digest must be a 64-character lowercase SHA-256 hex string.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "expectedRunId": trimmedRunID,
            "expectedDigest": trimmedDigest,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "approve_worktree_script",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return ThreadApproveWorktreeScriptResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            runID: (root["runId"] as? String) ?? trimmedRunID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func resyncThreadItem(
        environmentID: String?,
        subID: String,
        itemID: String
    ) async throws {
        let trimmedSub = subID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedItem = itemID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSub.isEmpty, !trimmedItem.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "resync_item requires non-empty subId and itemId.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil)
        let socketID = try requireAttachedSocket(for: envID)
        // Closed schema `ClientFrame::ResyncItem`: strictly `type`, `subId`, `itemId` (no `reqId`/`clientRequestId`).
        let frame: [String: Any] = [
            "type": "resync_item",
            "subId": trimmedSub,
            "itemId": trimmedItem,
        ]
        try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
    }

    public func retryThread(
        threadID: String,
        skipSetup: Bool? = nil,
        expectedRunID: String? = nil
    ) async throws -> ThreadRetryResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let skipSetup {
            payload["skipSetup"] = skipSetup
        }
        if let expectedRunID = expectedRunID?.trimmingCharacters(in: .whitespacesAndNewlines), !expectedRunID.isEmpty {
            payload["expectedRunId"] = expectedRunID
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "retry_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return ThreadRetryResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            runID: (root["runId"] as? String) ?? expectedRunID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    private static func parseQueueStateSnapshot(
        from obj: [String: Any],
        fallbackThreadID: String
    ) -> ThreadQueueStateSnapshot {
        let rawInputs = (obj["queuedInputs"] as? [[String: Any]]) ?? []
        let inputs: [ThreadQueuedInputSummary] = rawInputs.compactMap { item in
            guard let id = (item["inputId"] as? String), !id.isEmpty else { return nil }
            return ThreadQueuedInputSummary(
                inputID: id,
                text: (item["text"] as? String) ?? "",
                mode: (item["mode"] as? String) ?? "followup"
            )
        }
        return ThreadQueueStateSnapshot(
            threadID: (obj["threadId"] as? String) ?? fallbackThreadID,
            queueRevision: LiveGoatCoreClientProjections.uint64Value(obj["queueRevision"]) ?? 0,
            held: (obj["held"] as? Bool) ?? false,
            queuedInputs: inputs
        )
    }
}

extension CutoverGatedGoatCoreClient: GoatThreadOpsControlClientProtocol {
    public func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        try await gated("updating thread goal") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "controlThreadGoal")
            }
            return try await ops.controlThreadGoal(threadID: threadID, action: action)
        }
    }

    public func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        try await gated("updating thread persistence") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "controlThreadPersistence")
            }
            return try await ops.controlThreadPersistence(threadID: threadID, action: action, expectedRunID: expectedRunID)
        }
    }

    public func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        try await gated("merging thread back") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "mergeBackThread")
            }
            return try await ops.mergeBackThread(threadID: threadID, targetThreadID: targetThreadID, runID: runID)
        }
    }

    public func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        try await gated("restoring thread workspace") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "restoreThreadWorkspace")
            }
            return try await ops.restoreThreadWorkspace(threadID: threadID, mode: mode)
        }
    }

    public func changeThreadWorkspace(
        threadID: String,
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: ThreadWorkspaceExpectation,
        expectedBranch: ThreadWorkspaceExpectation
    ) async throws -> ThreadWorkspaceChangeResult {
        try await gated("changing thread workspace") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "changeThreadWorkspace")
            }
            return try await ops.changeThreadWorkspace(
                threadID: threadID,
                strategy: strategy,
                expectedWorktreePath: expectedWorktreePath,
                expectedBranch: expectedBranch
            )
        }
    }

    public func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        try await gated("reordering queued messages") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "reorderQueuedMessages")
            }
            return try await ops.reorderQueuedMessages(threadID: threadID, inputIDs: inputIDs, expectedQueueRevision: expectedQueueRevision)
        }
    }

    public func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        try await gated("promoting queued message") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "promoteQueuedToSteer")
            }
            return try await ops.promoteQueuedToSteer(threadID: threadID, inputID: inputID)
        }
    }

    public func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        try await gated("stopping held turn") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "stopHeldTurn")
            }
            return try await ops.stopHeldTurn(threadID: threadID, nativeTurnID: nativeTurnID)
        }
    }

    public func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        try await gated("reverting thread checkpoint") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "revertThreadCheckpoint")
            }
            return try await ops.revertThreadCheckpoint(threadID: threadID, turn: turn, restoreFiles: restoreFiles, undo: undo)
        }
    }

    public func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        try await gated("approving worktree script") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "approveWorktreeScript")
            }
            return try await ops.approveWorktreeScript(threadID: threadID, expectedRunID: expectedRunID, expectedDigest: expectedDigest)
        }
    }

    public func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {
        try await gated("resyncing thread item") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "resyncThreadItem")
            }
            try await ops.resyncThreadItem(environmentID: environmentID, subID: subID, itemID: itemID)
        }
    }

    public func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        try await gated("retrying thread") { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "retryThread")
            }
            return try await ops.retryThread(threadID: threadID, skipSetup: skipSetup, expectedRunID: expectedRunID)
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatThreadOpsControlClientProtocol {
    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "controlThreadGoal")
        }
        return try await ops.controlThreadGoal(threadID: threadID, action: action)
    }

    func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "controlThreadPersistence")
        }
        return try await ops.controlThreadPersistence(threadID: threadID, action: action, expectedRunID: expectedRunID)
    }

    func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mergeBackThread")
        }
        return try await ops.mergeBackThread(threadID: threadID, targetThreadID: targetThreadID, runID: runID)
    }

    func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "restoreThreadWorkspace")
        }
        return try await ops.restoreThreadWorkspace(threadID: threadID, mode: mode)
    }

    func changeThreadWorkspace(
        threadID: String,
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: ThreadWorkspaceExpectation,
        expectedBranch: ThreadWorkspaceExpectation
    ) async throws -> ThreadWorkspaceChangeResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "changeThreadWorkspace")
        }
        return try await ops.changeThreadWorkspace(
            threadID: threadID,
            strategy: strategy,
            expectedWorktreePath: expectedWorktreePath,
            expectedBranch: expectedBranch
        )
    }

    func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "reorderQueuedMessages")
        }
        return try await ops.reorderQueuedMessages(threadID: threadID, inputIDs: inputIDs, expectedQueueRevision: expectedQueueRevision)
    }

    func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "promoteQueuedToSteer")
        }
        return try await ops.promoteQueuedToSteer(threadID: threadID, inputID: inputID)
    }

    func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "stopHeldTurn")
        }
        return try await ops.stopHeldTurn(threadID: threadID, nativeTurnID: nativeTurnID)
    }

    func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "revertThreadCheckpoint")
        }
        return try await ops.revertThreadCheckpoint(threadID: threadID, turn: turn, restoreFiles: restoreFiles, undo: undo)
    }

    func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "approveWorktreeScript")
        }
        return try await ops.approveWorktreeScript(threadID: threadID, expectedRunID: expectedRunID, expectedDigest: expectedDigest)
    }

    func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "resyncThreadItem")
        }
        try await ops.resyncThreadItem(environmentID: environmentID, subID: subID, itemID: itemID)
    }

    func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "retryThread")
        }
        return try await ops.retryThread(threadID: threadID, skipSetup: skipSetup, expectedRunID: expectedRunID)
    }
}

// MARK: - PAR-11 Live Subscriptions Hub & Forwarding Hook

/// Per-`LiveGoatCoreClient` live subscription dispatcher managing `subscribe_*` / `unsubscribe`
/// lifecycles and inbound frame routing (`artifact_updated`, `pull_request_changed`,
/// `pull_request_refreshes`, `vcs_branch_changed`, `vcs_status_changed`, `workspace_watching`,
/// `workspace_changed`, `usage`, `fleet_usage`, `fleet_usage_delta`, `project_clones`).
final class LiveSubscriptionHub: @unchecked Sendable {
    static let shared = LiveSubscriptionHub()

    struct Entry {
        let clientID: ObjectIdentifier
        weak var client: LiveGoatCoreClient?
        let environmentID: String
        let subID: String
        let acceptedFrameTypes: Set<String>
        let onFrame: @Sendable (_ environmentID: String, _ frameType: String, _ root: [String: Any], _ rawJSON: String) -> Void
    }

    private final class WeakClientRef {
        weak var client: LiveGoatCoreClient?
        init(_ client: LiveGoatCoreClient) { self.client = client }
    }

    private struct EpochBucket {
        weak var client: LiveGoatCoreClient?
        var byEnv: [String: UInt64]
    }

    private let lock = NSLock()
    private let installLock = NSLock()
    private var hookedClients: [ObjectIdentifier: WeakClientRef] = [:]
    private var entriesBySubID: [String: Entry] = [:]
    private var artifactEpochsByClientAndEnv: [ObjectIdentifier: EpochBucket] = [:]

    func ensureHookInstalled(for client: LiveGoatCoreClient) {
        let clientID = ObjectIdentifier(client)
        installLock.lock()
        defer { installLock.unlock() }
        let shouldInstall: Bool = lock.withLock {
            // Prune only genuinely deallocated weak references so a live client that bumped
            // its artifact epoch before its first subscription never has its own state wiped
            // when reusing a previously freed heap address.
            for (id, ref) in hookedClients where ref.client == nil {
                hookedClients.removeValue(forKey: id)
            }
            for (id, bucket) in artifactEpochsByClientAndEnv where bucket.client == nil {
                artifactEpochsByClientAndEnv.removeValue(forKey: id)
            }
            entriesBySubID = entriesBySubID.filter { $0.value.client != nil }
            if let existingRef = hookedClients[clientID],
               let existing = existingRef.client,
               existing === client {
                return false
            }
            hookedClients[clientID] = WeakClientRef(client)
            return true
        }
        guard shouldInstall else { return }

        let dispatch: @Sendable (LiveGoatCoreClient, String, String, String, PreParsedJSONObject?) -> Void = { client, envID, socketID, rawJSON, preParsed in
            guard client.isCurrentSocket(environmentID: envID, socketID: socketID) else { return }
            let root = preParsed?.dict ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
            if let root, let frameType = root["type"] as? String {
                Self.forwardStandardExtendedRuntimeFrame(client: client, frameType: frameType, root: root, environmentID: envID)
                LiveSubscriptionHub.shared.routeInboundFrame(
                    for: client,
                    environmentID: envID,
                    frameType: frameType,
                    root: root,
                    rawJSON: rawJSON
                )
            }
            client.frames.handleInboundFrame(
                environmentID: envID,
                socketID: socketID,
                rawJSON: rawJSON,
                preParsedRoot: root,
                machineNameLookup: { client.machineDisplayName(for: $0) }
            )
        }

        if let uniFFI = client.bridge as? UniFFINativeClientBridge {
            uniFFI.setParsedInboundFrameHandler { [weak client] envID, socketID, rawJSON, preParsed in
                guard let client else { return }
                dispatch(client, envID, socketID, rawJSON, preParsed)
            }
        } else {
            client.bridge.setInboundFrameHandler { [weak client] envID, socketID, rawJSON in
                guard let client else { return }
                dispatch(client, envID, socketID, rawJSON, nil)
            }
        }
    }

    /// Preserves `LiveGoatCoreClient.forwardExtendedRuntimeFrames` verbatim when the forwarding hook is active.
    private static func forwardStandardExtendedRuntimeFrame(
        client: LiveGoatCoreClient,
        frameType: String,
        root: [String: Any],
        environmentID: String
    ) {
        switch frameType {
        case "thread_caught_up":
            client.frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty,
               let folded = root["foldedTurns"] as? [[String: Any]], !folded.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedEnv = (targetEnv?.isEmpty == false ? targetEnv! : environmentID)
                let scoped = HostScopedThreadID.format(environmentID: resolvedEnv, threadID: rawThreadID)
                client.historyPages.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: folded)
                if let remoteNode = targetEnv, !remoteNode.isEmpty, remoteNode != environmentID {
                    let remoteScoped = HostScopedThreadID.format(
                        environmentID: environmentID,
                        threadID: "goat2-remote:\(remoteNode):\(rawThreadID)"
                    )
                    client.historyPages.recordFoldedTurns(scopedThreadID: remoteScoped, foldedTurns: folded)
                }
            }
        case "item_started", "pull_request_changed", "pull_request_refreshes":
            client.frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
        default:
            break
        }
    }

    func register(
        client: LiveGoatCoreClient,
        environmentID: String,
        subID: String,
        acceptedFrameTypes: Set<String>,
        onFrame: @escaping @Sendable (_ environmentID: String, _ frameType: String, _ root: [String: Any], _ rawJSON: String) -> Void
    ) {
        ensureHookInstalled(for: client)
        let entry = Entry(
            clientID: ObjectIdentifier(client),
            client: client,
            environmentID: environmentID,
            subID: subID,
            acceptedFrameTypes: acceptedFrameTypes,
            onFrame: onFrame
        )
        lock.withLock {
            entriesBySubID[subID] = entry
        }
    }

    /// Removes the subscription entry and returns `true` iff it was still registered (guarantees idempotent `unsubscribe`).
    @discardableResult
    func unregister(subID: String) -> Bool {
        lock.withLock {
            entriesBySubID.removeValue(forKey: subID) != nil
        }
    }

    func bumpArtifactEpoch(for client: LiveGoatCoreClient, environmentID: String) -> UInt64 {
        let clientID = ObjectIdentifier(client)
        return lock.withLock {
            var bucket: EpochBucket
            if let existing = artifactEpochsByClientAndEnv[clientID], existing.client === client {
                bucket = existing
            } else {
                bucket = EpochBucket(client: client, byEnv: [:])
            }
            let next = (bucket.byEnv[environmentID] ?? 0) &+ 1
            bucket.byEnv[environmentID] = next
            artifactEpochsByClientAndEnv[clientID] = bucket
            return next
        }
    }

    func artifactEpoch(for client: LiveGoatCoreClient, environmentID: String) -> UInt64 {
        let clientID = ObjectIdentifier(client)
        return lock.withLock {
            guard let bucket = artifactEpochsByClientAndEnv[clientID], bucket.client === client else {
                return 0
            }
            return bucket.byEnv[environmentID] ?? 0
        }
    }

    func routeInboundFrame(
        for client: LiveGoatCoreClient,
        environmentID: String,
        frameType: String,
        root: [String: Any],
        rawJSON: String
    ) {
        let clientID = ObjectIdentifier(client)
        if frameType == "artifact_updated" || frameType == "artifact_changed" {
            _ = bumpArtifactEpoch(for: client, environmentID: environmentID)
        }
        let subID = (root["subId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let matching: [Entry] = lock.withLock {
            if !subID.isEmpty {
                guard let exact = entriesBySubID[subID],
                      exact.clientID == clientID,
                      exact.client === client,
                      exact.environmentID == environmentID,
                      exact.acceptedFrameTypes.contains(frameType) else {
                    return []
                }
                return [exact]
            }
            return entriesBySubID.values.filter {
                $0.clientID == clientID &&
                    $0.client === client &&
                    $0.environmentID == environmentID &&
                    $0.acceptedFrameTypes.contains(frameType)
            }
        }
        for entry in matching {
            entry.onFrame(environmentID, frameType, root, rawJSON)
        }
    }
}

extension LiveGoatCoreClient {
    /// Opens a closed-schema raw subscription stream (`subscribe_*`) and guarantees a single
    /// `{"type":"unsubscribe","subId":"..."}` frame on cancellation or view disappear.
    func openLiveSubscriptionStream<Event: Sendable>(
        environmentID: String,
        subscribeType: String,
        subIDPrefix: String,
        extraFields: [String: Any] = [:],
        acceptedFrameTypes: Set<String>,
        decode: @escaping @Sendable (_ environmentID: String, _ subID: String, _ frameType: String, _ root: [String: Any], _ rawJSON: String) -> Event?
    ) -> AsyncStream<Event> {
        AsyncStream(bufferingPolicy: .bufferingNewest(32)) { continuation in
            guard let socketID = try? self.requireAttachedSocket(for: environmentID) else {
                continuation.finish()
                return
            }
            let subID = "\(subIDPrefix)-\(UUID().uuidString.lowercased())"
            LiveSubscriptionHub.shared.register(
                client: self,
                environmentID: environmentID,
                subID: subID,
                acceptedFrameTypes: acceptedFrameTypes
            ) { envID, frameType, root, rawJSON in
                if let event = decode(envID, subID, frameType, root, rawJSON) {
                    continuation.yield(event)
                }
            }
            var frame = extraFields
            frame["type"] = subscribeType
            frame["subId"] = subID
            do {
                try self.bridge.sendRawText(
                    socketID: socketID,
                    text: LiveGoatCoreClientProjections.encodeJSON(frame)
                )
            } catch {
                LiveSubscriptionHub.shared.unregister(subID: subID)
                continuation.finish()
                return
            }
            continuation.onTermination = { [weak self] _ in
                guard LiveSubscriptionHub.shared.unregister(subID: subID), let self else { return }
                // Only emit `unsubscribe` if the same socket is still active; a closed/replaced socket
                // already dropped server-side subscriptions.
                let currentSocket = self.lock.withLock { self.socketIDByEnv[environmentID] }
                guard currentSocket == socketID else { return }
                let unsub: [String: Any] = [
                    "type": "unsubscribe",
                    "subId": subID,
                ]
                try? self.bridge.sendRawText(
                    socketID: socketID,
                    text: LiveGoatCoreClientProjections.encodeJSON(unsub)
                )
            }
        }
    }
}

extension LiveGoatCoreClient: GoatLiveSubscriptionsClientProtocol {
    public func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent> {
        guard let panel = try? resolvePanelTransport(for: target.environmentId.isEmpty ? nil : target.environmentId),
              let cwd = try? resolvePullRequestCwd(
                  environmentID: panel.logicalEnvironmentID,
                  projectID: target.projectId,
                  threadID: target.threadId,
                  transportEnvironmentID: panel.transportEnvironmentID
              ) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ]
        if let tid = target.threadId?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            extra["threadId"] = Self.unwrapWireThreadID(tid)
        }
        if let remote = panel.remoteMachine {
            extra["machine"] = remote.wireObject
        }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID,
            subscribeType: "subscribe_pull_request",
            subIDPrefix: "sub-pr",
            extraFields: extra,
            acceptedFrameTypes: ["pull_request_changed"]
        ) { envID, subID, _, root, rawJSON in
            let detailObj = root["detail"] as? [String: Any]
            let summaryObj = (detailObj?["summary"] as? [String: Any]) ?? detailObj
            let number = LiveGoatCoreClientProjections.uint64Value(summaryObj?["number"]).map(Int.init)
            let state = summaryObj?["state"] as? String
            let title = summaryObj?["title"] as? String
            let detailJSON = detailObj.map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? rawJSON
            return LivePullRequestSubscriptionEvent(
                environmentID: envID,
                subID: subID,
                number: number,
                state: state,
                title: title,
                rawDetailJSON: detailJSON
            )
        }
    }

    public func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID,
            subscribeType: "subscribe_pull_request_refreshes",
            subIDPrefix: "sub-pr-refreshes",
            acceptedFrameTypes: ["pull_request_refreshes"]
        ) { env, subID, _, root, _ in
            let epoch = LiveGoatCoreClientProjections.uint64Value(root["epoch"]) ?? 0
            return LivePullRequestRefreshEvent(environmentID: env, subID: subID, epoch: epoch)
        }
    }

    public func subscribeVcsBranch(
        environmentID: String?,
        cwd: String,
        threadID: String? = nil
    ) -> AsyncStream<LiveVcsBranchSubscriptionEvent> {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty,
              let panel = try? resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = ["cwd": trimmedCwd]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            extra["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine {
            extra["machine"] = remote.wireObject
        }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID,
            subscribeType: "subscribe_vcs_branch",
            subIDPrefix: "sub-vcs-branch",
            extraFields: extra,
            acceptedFrameTypes: ["vcs_branch_changed"]
        ) { env, subID, _, root, _ in
            LiveVcsBranchSubscriptionEvent(
                environmentID: env,
                subID: subID,
                cwd: (root["cwd"] as? String) ?? trimmedCwd,
                refName: root["refName"] as? String,
                isRepo: (root["isRepo"] as? Bool) ?? true
            )
        }
    }

    public func subscribeVcsStatus(
        environmentID: String?,
        cwd: String,
        threadID: String? = nil,
        includePR: Bool? = nil,
        includeBranchChanges: Bool? = nil
    ) -> AsyncStream<LiveVcsStatusSubscriptionEvent> {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty,
              let panel = try? resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = ["cwd": trimmedCwd]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            extra["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let includePR { extra["includePr"] = includePR }
        if let includeBranchChanges { extra["includeBranchChanges"] = includeBranchChanges }
        if let remote = panel.remoteMachine {
            extra["machine"] = remote.wireObject
        }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID,
            subscribeType: "subscribe_vcs_status",
            subIDPrefix: "sub-vcs-status",
            extraFields: extra,
            acceptedFrameTypes: ["vcs_status_changed"]
        ) { env, subID, _, root, rawJSON in
            let statusJSON = (root["status"] as? [String: Any])
                .map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? rawJSON
            return LiveVcsStatusSubscriptionEvent(
                environmentID: env,
                subID: subID,
                cwd: (root["cwd"] as? String) ?? trimmedCwd,
                revision: LiveGoatCoreClientProjections.uint64Value(root["revision"]) ?? 0,
                updateKind: root["updateKind"] as? String,
                rawStatusJSON: statusJSON
            )
        }
    }

    public func subscribeWorkspace(
        environmentID: String?,
        cwd: String,
        directories: [String],
        threadID: String? = nil
    ) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty,
              let panel = try? resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = [
            "cwd": trimmedCwd,
            "directories": directories,
        ]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            extra["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine {
            extra["machine"] = remote.wireObject
        }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID,
            subscribeType: "subscribe_workspace",
            subIDPrefix: "sub-ws",
            extraFields: extra,
            acceptedFrameTypes: ["workspace_watching", "workspace_changed"]
        ) { env, subID, frameType, root, _ in
            let dirs = (root["directories"] as? [String]) ?? []
            if frameType == "workspace_watching" {
                let failed = (root["failed"] as? [String]) ?? []
                return .watching(environmentID: env, subID: subID, directories: dirs, failed: failed)
            }
            let overflow = (root["overflow"] as? Bool) ?? false
            return .changed(environmentID: env, subID: subID, directories: dirs, overflow: overflow)
        }
    }

    public func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID,
            subscribeType: "subscribe_usage",
            subIDPrefix: "sub-usage",
            acceptedFrameTypes: ["usage"]
        ) { env, subID, _, root, rawJSON in
            let snapJSON = (root["snapshot"] as? [String: Any])
                .map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? rawJSON
            return LiveUsageSubscriptionEvent(environmentID: env, subID: subID, rawSnapshotJSON: snapJSON)
        }
    }

    public func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID,
            subscribeType: "subscribe_fleet_usage",
            subIDPrefix: "sub-fleet-usage",
            acceptedFrameTypes: ["fleet_usage", "fleet_usage_delta"]
        ) { env, subID, frameType, root, _ in
            let seq = LiveGoatCoreClientProjections.uint64Value(root["seq"]) ?? 0
            if frameType == "fleet_usage_delta" {
                let updated = (root["updated"] as? [[String: Any]]) ?? []
                let updatedData = (try? JSONSerialization.data(withJSONObject: updated, options: [.sortedKeys])) ?? Data("[]".utf8)
                let updatedJSON = String(data: updatedData, encoding: .utf8) ?? "[]"
                let removed = (root["removed"] as? [String]) ?? []
                return .delta(environmentID: env, subID: subID, seq: seq, rawUpdatedJSON: updatedJSON, removed: removed)
            }
            let machines = (root["machines"] as? [[String: Any]]) ?? []
            let machinesData = (try? JSONSerialization.data(withJSONObject: machines, options: [.sortedKeys])) ?? Data("[]".utf8)
            let machinesJSON = String(data: machinesData, encoding: .utf8) ?? "[]"
            return .snapshot(environmentID: env, subID: subID, seq: seq, rawMachinesJSON: machinesJSON)
        }
    }

    public func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID,
            subscribeType: "subscribe_project_clones",
            subIDPrefix: "sub-clones",
            acceptedFrameTypes: ["project_clones"]
        ) { env, subID, _, root, _ in
            let rawClones = (root["clones"] as? [[String: Any]]) ?? []
            let clones: [LiveProjectCloneRecord] = rawClones.compactMap { item in
                guard let id = (item["cloneId"] as? String) ?? (item["id"] as? String), !id.isEmpty else {
                    return nil
                }
                let phase = (item["phase"] as? String) ?? (item["status"] as? String) ?? "running"
                let remoteURL = (item["remoteUrl"] as? String) ?? (item["repoUrl"] as? String)
                let destinationPath = (item["destinationPath"] as? String)
                    ?? (item["targetPath"] as? String)
                    ?? (item["path"] as? String)
                return LiveProjectCloneRecord(
                    id: id,
                    phase: phase,
                    stage: item["stage"] as? String,
                    remoteURL: remoteURL,
                    destinationPath: destinationPath,
                    error: item["error"] as? String
                )
            }
            return LiveProjectClonesSubscriptionEvent(environmentID: env, subID: subID, clones: clones)
        }
    }
}

extension CutoverGatedGoatCoreClient: GoatLiveSubscriptionsClientProtocol {
    public func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribePullRequest(target: target) ?? AsyncStream { $0.finish() }
    }

    public func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribePullRequestRefreshes(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }

    public func subscribeVcsBranch(environmentID: String?, cwd: String, threadID: String?) -> AsyncStream<LiveVcsBranchSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribeVcsBranch(environmentID: environmentID, cwd: cwd, threadID: threadID) ?? AsyncStream { $0.finish() }
    }

    public func subscribeVcsStatus(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) -> AsyncStream<LiveVcsStatusSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribeVcsStatus(environmentID: environmentID, cwd: cwd, threadID: threadID, includePR: includePR, includeBranchChanges: includeBranchChanges) ?? AsyncStream { $0.finish() }
    }

    public func subscribeWorkspace(environmentID: String?, cwd: String, directories: [String], threadID: String?) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribeWorkspace(environmentID: environmentID, cwd: cwd, directories: directories, threadID: threadID) ?? AsyncStream { $0.finish() }
    }

    public func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribeUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }

    public func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribeFleetUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }

    public func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent> {
        (underlying as? any GoatLiveSubscriptionsClientProtocol)?.subscribeProjectClones(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }
}

extension DeferredLiveGoatCoreClient: GoatLiveSubscriptionsClientProtocol {
    func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribePullRequest(target: target) ?? AsyncStream { $0.finish() }
    }

    func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribePullRequestRefreshes(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }

    func subscribeVcsBranch(environmentID: String?, cwd: String, threadID: String?) -> AsyncStream<LiveVcsBranchSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribeVcsBranch(environmentID: environmentID, cwd: cwd, threadID: threadID) ?? AsyncStream { $0.finish() }
    }

    func subscribeVcsStatus(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) -> AsyncStream<LiveVcsStatusSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribeVcsStatus(environmentID: environmentID, cwd: cwd, threadID: threadID, includePR: includePR, includeBranchChanges: includeBranchChanges) ?? AsyncStream { $0.finish() }
    }

    func subscribeWorkspace(environmentID: String?, cwd: String, directories: [String], threadID: String?) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribeWorkspace(environmentID: environmentID, cwd: cwd, directories: directories, threadID: threadID) ?? AsyncStream { $0.finish() }
    }

    func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribeUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }

    func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribeFleetUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }

    func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol)?.subscribeProjectClones(environmentID: environmentID) ?? AsyncStream { $0.finish() }
    }
}

// MARK: - PAR-12 Secondary Settings RPCs (`GoatSecondarySettingsClientProtocol`)

extension LiveGoatCoreClient: GoatSecondarySettingsClientProtocol {
    public func rotateWebhookToken(
        environmentID: String,
        scheduledTaskID: String
    ) async throws -> GoatScheduledTaskWebhookRotationResult {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "rotate_webhook_token",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["scheduledTaskId": trimmedTaskID]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if let rotation = root["scheduledTaskWebhookRotation"] as? [String: Any],
           let taskObj = rotation["task"] as? [String: Any] {
            let decoded = try Self.decodeScheduledTask(taskObj)
            let alreadyRevealed = (rotation["secretAlreadyRevealed"] as? Bool) ?? false
            let secret = alreadyRevealed ? nil : (rotation["webhookSecretOnce"] as? String)
            return GoatScheduledTaskWebhookRotationResult(
                task: decoded,
                webhookSecretOnce: secret,
                secretAlreadyRevealed: alreadyRevealed
            )
        }
        guard let taskObj = root["scheduledTask"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Host returned an unexpected rotate_webhook_token response.")
        }
        let decoded = try Self.decodeScheduledTask(taskObj)
        return GoatScheduledTaskWebhookRotationResult(
            task: decoded,
            webhookSecretOnce: root["webhookSecretOnce"] as? String,
            secretAlreadyRevealed: (root["secretAlreadyRevealed"] as? Bool) ?? false
        )
    }

    public func listWebhookDeliveries(
        environmentID: String,
        scheduledTaskID: String,
        deliveryID: String? = nil
    ) async throws -> [WebhookDeliveryRecord] {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var payload: [String: Any] = ["scheduledTaskId": trimmedTaskID]
        if let deliveryID = deliveryID?.trimmingCharacters(in: .whitespacesAndNewlines), !deliveryID.isEmpty {
            payload["deliveryId"] = deliveryID
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_webhook_deliveries",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let items = (root["webhookDeliveries"] as? [[String: Any]]) ?? []
        return items.compactMap(Self.parseWebhookDelivery)
    }

    public func replayWebhookDelivery(
        environmentID: String,
        scheduledTaskID: String,
        deliveryID: String
    ) async throws -> WebhookDeliveryActionResult {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedDeliveryID = deliveryID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty, !trimmedDeliveryID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID and delivery ID are required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "replay_webhook_delivery",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "scheduledTaskId": trimmedTaskID,
                "deliveryId": trimmedDeliveryID,
            ]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return WebhookDeliveryActionResult(
            deliveryID: (root["webhookDeliveryId"] as? String) ?? trimmedDeliveryID
        )
    }

    public func testWebhookTask(
        environmentID: String,
        scheduledTaskID: String,
        body: String? = nil
    ) async throws -> WebhookDeliveryActionResult {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var payload: [String: Any] = ["scheduledTaskId": trimmedTaskID]
        if let body {
            payload["body"] = body
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "test_webhook_task",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return WebhookDeliveryActionResult(
            deliveryID: (root["webhookDeliveryId"] as? String) ?? ""
        )
    }

    public func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_app_event_catalog",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let items = (root["appEventCatalog"] as? [[String: Any]]) ?? []
        return items.compactMap { item in
            guard let provider = item["provider"] as? String,
                  let connectionID = item["connectionId"] as? String,
                  let label = item["label"] as? String else {
                return nil
            }
            return AppEventCatalogRecord(
                provider: provider,
                connectionID: connectionID,
                accountID: item["accountId"] as? String,
                label: label,
                eventTypes: (item["eventTypes"] as? [String]) ?? [],
                transport: (item["transport"] as? String) ?? "",
                available: (item["available"] as? Bool) ?? false,
                unavailableReason: item["unavailableReason"] as? String
            )
        }
    }

    public func listAppEventAttempts(
        environmentID: String,
        scheduledTaskID: String
    ) async throws -> [AppEventAttemptRecord] {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_app_event_attempts",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["scheduledTaskId": trimmedTaskID]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let items = (root["appEventAttempts"] as? [[String: Any]]) ?? []
        return items.compactMap(Self.parseAppEventAttempt)
    }

    public func testAppEventTask(
        environmentID: String,
        scheduledTaskID: String,
        text: String? = nil
    ) async throws -> AppEventAttemptRecord {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var payload: [String: Any] = ["scheduledTaskId": trimmedTaskID]
        if let text {
            payload["text"] = text
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "test_app_event_task",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if let attemptObj = root["appEventAttempt"] as? [String: Any],
           let parsed = Self.parseAppEventAttempt(attemptObj) {
            return parsed
        }
        return AppEventAttemptRecord(
            id: UUID().uuidString,
            taskID: trimmedTaskID,
            provider: "",
            eventType: "test",
            receivedAt: "",
            outcome: "accepted",
            summary: text
        )
    }

    public func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        // 1-hop strictly (`phone_policy.rs:84`): route directly if paired peer, else fail closed; never send `machine`.
        let (envID, wireThreadID) = try resolveDirectOneHopThreadTarget(threadID: threadID, operation: "list_computer_use_apps")
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_computer_use_apps",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["threadId": wireThreadID]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseComputerUseApps(from: (root["computerUseApps"] as? [String: Any]) ?? root, fallbackThreadID: wireThreadID)
    }

    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "resume_computer_use",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let stateObj = (root["computerUseState"] as? [String: Any]) ?? root
        let emergencyStopped = (stateObj["emergencyStopped"] as? Bool)
            ?? (stateObj["stopped"] as? Bool)
            ?? false
        return ComputerUseControlSnapshot(
            emergencyStopped: emergencyStopped,
            reason: stateObj["reason"] as? String,
            stoppedAtMs: LiveGoatCoreClientProjections.uint64Value(stateObj["stoppedAt"])
        )
    }

    public func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        let trimmedApp = app.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedApp.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "App name cannot be empty for revoke_computer_use_app.")
        }
        // 1-hop strictly (`phone_policy.rs:87`): route directly if paired peer, else fail closed; never send `machine`.
        let (envID, wireThreadID) = try resolveDirectOneHopThreadTarget(threadID: threadID, operation: "revoke_computer_use_app")
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "revoke_computer_use_app",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "threadId": wireThreadID,
                "app": trimmedApp,
            ]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseComputerUseApps(from: (root["computerUseApps"] as? [String: Any]) ?? root, fallbackThreadID: wireThreadID)
    }

    public func rescanGlobalSkills(
        environmentID: String,
        threadID: String? = nil,
        cwd: String? = nil,
        includeBuiltIn: Bool? = nil
    ) async throws -> GlobalSkillsInventorySnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var payload: [String: Any] = [:]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = Self.unwrapWireThreadID(tid)
        }
        if let cwd = cwd?.trimmingCharacters(in: .whitespacesAndNewlines), !cwd.isEmpty {
            payload["cwd"] = cwd
        }
        if let includeBuiltIn {
            payload["includeBuiltIn"] = includeBuiltIn
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "rescan_global_skills",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let invObj = (root["globalSkills"] as? [String: Any]) ?? root
        let dir = (invObj["globalSkillsDir"] as? String) ?? ""
        let rawSkills = (invObj["skills"] as? [[String: Any]]) ?? []
        let skills: [GlobalSkillRecord] = rawSkills.compactMap { item in
            guard let name = item["name"] as? String, !name.isEmpty else { return nil }
            return GlobalSkillRecord(
                name: name,
                path: (item["path"] as? String) ?? "",
                scope: (item["scope"] as? String) ?? "global",
                enabled: (item["enabled"] as? Bool) ?? true,
                displayName: item["displayName"] as? String,
                description: item["description"] as? String,
                slug: item["slug"] as? String,
                pluginName: item["pluginName"] as? String
            )
        }
        return GlobalSkillsInventorySnapshot(globalSkillsDir: dir, skills: skills)
    }

    public func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        let trimmedBotID = botID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedBotID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot ID cannot be empty for list_bot_notes.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_bot_notes",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": trimmedBotID]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseBotNotesSnapshot(from: (root["notes"] as? [String: Any]) ?? root)
    }

    public func writeBotNotes(
        environmentID: String,
        botID: String,
        text: String,
        expectedRevision: String? = nil
    ) async throws -> BotNotesSnapshot {
        let trimmedBotID = botID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedBotID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot ID cannot be empty for write_bot_notes.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var payload: [String: Any] = [
            "botId": trimmedBotID,
            "text": text,
        ]
        if let expectedRevision = expectedRevision?.trimmingCharacters(in: .whitespacesAndNewlines),
           !expectedRevision.isEmpty {
            payload["expectedRevision"] = expectedRevision
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "write_bot_notes",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseBotNotesSnapshot(from: (root["notes"] as? [String: Any]) ?? root)
    }

    public func fleetUpdateCheck(
        environmentID: String,
        includeRuntimes: Bool? = nil,
        force: Bool? = nil,
        hosts: [String]? = nil
    ) async throws -> FleetUpdateCheckSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        // Per `crates/goat2-host-ws/src/ws/phone_policy.rs:28-35`, paired phones default to `["local"]`
        // (1-hop, never pivoting through a host to peers unless explicitly supplied).
        let effectiveHosts = hosts ?? ["local"]
        var payload: [String: Any] = ["hosts": effectiveHosts]
        if let includeRuntimes { payload["includeRuntimes"] = includeRuntimes }
        if let force { payload["force"] = force }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "fleet_update_check",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let checkObj = (root["fleetUpdateCheck"] as? [String: Any]) ?? root
        let servers = (checkObj["appAndServers"] as? [[String: Any]]) ?? []
        let runtimes = (checkObj["runtimes"] as? [[String: Any]]) ?? []
        let errors = (checkObj["errors"] as? [[String: Any]]) ?? []
        return FleetUpdateCheckSnapshot(
            checkedAt: (checkObj["checkedAt"] as? String) ?? "",
            checkingMore: (checkObj["checkingMore"] as? Bool) ?? false,
            timedOutHosts: (checkObj["timedOutHosts"] as? [String]) ?? [],
            hostErrorCount: errors.count,
            serverUpdateCount: servers.count,
            runtimeUpdateCount: runtimes.count
        )
    }

    private static func parseWebhookDelivery(_ item: [String: Any]) -> WebhookDeliveryRecord? {
        guard let id = item["id"] as? String, !id.isEmpty else { return nil }
        return WebhookDeliveryRecord(
            id: id,
            taskID: (item["taskId"] as? String) ?? "",
            receivedAt: (item["receivedAt"] as? String) ?? "",
            method: (item["method"] as? String) ?? "POST",
            contentType: item["contentType"] as? String,
            bodyBytes: LiveGoatCoreClientProjections.uint64Value(item["bodyBytes"]) ?? 0,
            outcome: (item["outcome"] as? String) ?? "",
            signatureVerified: (item["signatureVerified"] as? Bool) ?? false,
            pendingWindow: item["pendingWindow"] as? Bool,
            firingAccepted: item["firingAccepted"] as? Bool,
            missingFields: (item["missingFields"] as? [String]) ?? [],
            error: item["error"] as? String,
            query: item["query"] as? String,
            headers: item["headers"] as? [String: String],
            body: item["body"] as? String,
            bodyTruncated: item["bodyTruncated"] as? Bool,
            renderedPrompt: item["renderedPrompt"] as? String
        )
    }

    private static func parseAppEventAttempt(_ item: [String: Any]) -> AppEventAttemptRecord? {
        guard let id = item["id"] as? String, !id.isEmpty else { return nil }
        return AppEventAttemptRecord(
            id: id,
            taskID: (item["taskId"] as? String) ?? "",
            provider: (item["provider"] as? String) ?? "",
            eventType: (item["eventType"] as? String) ?? "",
            receivedAt: (item["receivedAt"] as? String) ?? "",
            outcome: (item["outcome"] as? String) ?? "",
            reason: item["reason"] as? String,
            firingID: item["firingId"] as? String,
            summary: item["summary"] as? String
        )
    }

    private static func parseComputerUseApps(from obj: [String: Any], fallbackThreadID: String) -> ComputerUseAppsSnapshot {
        let rawApps = (obj["apps"] as? [[String: Any]]) ?? []
        let appNames = rawApps.compactMap { $0["app"] as? String }
        return ComputerUseAppsSnapshot(
            threadID: (obj["threadId"] as? String) ?? fallbackThreadID,
            apps: appNames
        )
    }

    private static func parseBotNotesSnapshot(from obj: [String: Any]) -> BotNotesSnapshot {
        let rawNotes = (obj["notes"] as? [[String: Any]]) ?? []
        let entries: [BotNoteEntry] = rawNotes.compactMap { item in
            guard let text = item["text"] as? String else { return nil }
            let idx = LiveGoatCoreClientProjections.uint64Value(item["index"]).map(Int.init) ?? 0
            return BotNoteEntry(
                index: idx,
                date: item["date"] as? String,
                text: text,
                replaces: item["replaces"] as? String,
                replacedBy: LiveGoatCoreClientProjections.uint64Value(item["replacedBy"]).map(Int.init)
            )
        }
        return BotNotesSnapshot(
            revision: obj["revision"] as? String,
            notes: entries,
            truncated: (obj["truncated"] as? Bool) ?? false
        )
    }
}

extension CutoverGatedGoatCoreClient: GoatSecondarySettingsClientProtocol {
    public func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        try await gated("rotating webhook token") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "rotateWebhookToken")
            }
            return try await sec.rotateWebhookToken(environmentID: environmentID, scheduledTaskID: scheduledTaskID)
        }
    }

    public func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String?) async throws -> [WebhookDeliveryRecord] {
        try await gated("listing webhook deliveries") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listWebhookDeliveries")
            }
            return try await sec.listWebhookDeliveries(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID)
        }
    }

    public func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        try await gated("replaying webhook delivery") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "replayWebhookDelivery")
            }
            return try await sec.replayWebhookDelivery(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID)
        }
    }

    public func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String?) async throws -> WebhookDeliveryActionResult {
        try await gated("testing webhook task") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "testWebhookTask")
            }
            return try await sec.testWebhookTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, body: body)
        }
    }

    public func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] {
        try await gated("listing app event catalog") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listAppEventCatalog")
            }
            return try await sec.listAppEventCatalog(environmentID: environmentID)
        }
    }

    public func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] {
        try await gated("listing app event attempts") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listAppEventAttempts")
            }
            return try await sec.listAppEventAttempts(environmentID: environmentID, scheduledTaskID: scheduledTaskID)
        }
    }

    public func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String?) async throws -> AppEventAttemptRecord {
        try await gated("testing app event task") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "testAppEventTask")
            }
            return try await sec.testAppEventTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, text: text)
        }
    }

    public func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        try await gated("listing computer use apps") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listComputerUseApps")
            }
            return try await sec.listComputerUseApps(threadID: threadID)
        }
    }

    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        try await gated("resuming computer use") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "resumeComputerUse")
            }
            return try await sec.resumeComputerUse(environmentID: environmentID)
        }
    }

    public func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        try await gated("revoking computer use app") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "revokeComputerUseApp")
            }
            return try await sec.revokeComputerUseApp(threadID: threadID, app: app)
        }
    }

    public func rescanGlobalSkills(environmentID: String, threadID: String?, cwd: String?, includeBuiltIn: Bool?) async throws -> GlobalSkillsInventorySnapshot {
        try await gated("rescanning global skills") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "rescanGlobalSkills")
            }
            return try await sec.rescanGlobalSkills(environmentID: environmentID, threadID: threadID, cwd: cwd, includeBuiltIn: includeBuiltIn)
        }
    }

    public func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        try await gated("listing bot notes") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listBotNotes")
            }
            return try await sec.listBotNotes(environmentID: environmentID, botID: botID)
        }
    }

    public func writeBotNotes(environmentID: String, botID: String, text: String, expectedRevision: String?) async throws -> BotNotesSnapshot {
        try await gated("writing bot notes") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "writeBotNotes")
            }
            return try await sec.writeBotNotes(environmentID: environmentID, botID: botID, text: text, expectedRevision: expectedRevision)
        }
    }

    public func fleetUpdateCheck(environmentID: String, includeRuntimes: Bool?, force: Bool?, hosts: [String]?) async throws -> FleetUpdateCheckSnapshot {
        try await gated("checking fleet updates") { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "fleetUpdateCheck")
            }
            return try await sec.fleetUpdateCheck(environmentID: environmentID, includeRuntimes: includeRuntimes, force: force, hosts: hosts)
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatSecondarySettingsClientProtocol {
    func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "rotateWebhookToken")
        }
        return try await sec.rotateWebhookToken(environmentID: environmentID, scheduledTaskID: scheduledTaskID)
    }

    func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String?) async throws -> [WebhookDeliveryRecord] {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listWebhookDeliveries")
        }
        return try await sec.listWebhookDeliveries(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID)
    }

    func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "replayWebhookDelivery")
        }
        return try await sec.replayWebhookDelivery(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID)
    }

    func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String?) async throws -> WebhookDeliveryActionResult {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "testWebhookTask")
        }
        return try await sec.testWebhookTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, body: body)
    }

    func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listAppEventCatalog")
        }
        return try await sec.listAppEventCatalog(environmentID: environmentID)
    }

    func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listAppEventAttempts")
        }
        return try await sec.listAppEventAttempts(environmentID: environmentID, scheduledTaskID: scheduledTaskID)
    }

    func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String?) async throws -> AppEventAttemptRecord {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "testAppEventTask")
        }
        return try await sec.testAppEventTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, text: text)
    }

    func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listComputerUseApps")
        }
        return try await sec.listComputerUseApps(threadID: threadID)
    }

    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "resumeComputerUse")
        }
        return try await sec.resumeComputerUse(environmentID: environmentID)
    }

    func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "revokeComputerUseApp")
        }
        return try await sec.revokeComputerUseApp(threadID: threadID, app: app)
    }

    func rescanGlobalSkills(environmentID: String, threadID: String?, cwd: String?, includeBuiltIn: Bool?) async throws -> GlobalSkillsInventorySnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "rescanGlobalSkills")
        }
        return try await sec.rescanGlobalSkills(environmentID: environmentID, threadID: threadID, cwd: cwd, includeBuiltIn: includeBuiltIn)
    }

    func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listBotNotes")
        }
        return try await sec.listBotNotes(environmentID: environmentID, botID: botID)
    }

    func writeBotNotes(environmentID: String, botID: String, text: String, expectedRevision: String?) async throws -> BotNotesSnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "writeBotNotes")
        }
        return try await sec.writeBotNotes(environmentID: environmentID, botID: botID, text: text, expectedRevision: expectedRevision)
    }

    func fleetUpdateCheck(environmentID: String, includeRuntimes: Bool?, force: Bool?, hosts: [String]?) async throws -> FleetUpdateCheckSnapshot {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "fleetUpdateCheck")
        }
        return try await sec.fleetUpdateCheck(environmentID: environmentID, includeRuntimes: includeRuntimes, force: force, hosts: hosts)
    }
}

// MARK: - PAR-13 Git & Workspace RPCs (Non-PR methods; PR diff contents in `+PullRequestsV2.swift`)

extension LiveGoatCoreClient {
    public func loadVcsCommits(threadID: String, runID: String? = nil) async throws -> LocalGitCommitListSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty {
            payload["runId"] = runID
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        // `ClientFrame::VcsCommits` is a read frame with `reqId` only (NO `clientRequestId`).
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "vcs_commits",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: nil
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let listObj = (root["list"] as? [String: Any]) ?? root
        let rawCommits = (listObj["commits"] as? [[String: Any]]) ?? []
        let commits: [LocalGitCommitRecord] = rawCommits.compactMap { item in
            guard let sha = item["sha"] as? String, !sha.isEmpty else { return nil }
            return LocalGitCommitRecord(
                sha: sha,
                subject: (item["subject"] as? String) ?? "",
                author: (item["author"] as? String) ?? "",
                committedAt: (item["committedAt"] as? String) ?? "",
                parents: (item["parents"] as? [String]) ?? []
            )
        }
        return LocalGitCommitListSnapshot(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            commits: commits,
            truncated: (listObj["truncated"] as? Bool) ?? false
        )
    }

    public func writeWorkspaceFile(
        environmentID: String?,
        cwd: String,
        threadID: String,
        relativePath: String,
        contents: String,
        expectedVersion: String? = nil,
        textFormat: WorkspaceFileTextFormat? = nil
    ) async throws -> WorkspaceFileWrittenResult {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPath = relativePath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty, !trimmedPath.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "workspace_write_file requires non-empty cwd and relativePath.")
        }
        let target = try resolveReadPageTarget(
            threadID: threadID,
            machineID: environmentID?.isEmpty == false ? environmentID : nil
        )
        var payload: [String: Any] = [
            "cwd": trimmedCwd,
            "threadId": target.wireThreadID,
            "relativePath": trimmedPath,
            "contents": contents,
        ]
        if let expectedVersion = expectedVersion?.trimmingCharacters(in: .whitespacesAndNewlines),
           !expectedVersion.isEmpty {
            payload["expectedVersion"] = expectedVersion
        }
        if let textFormat {
            payload["textFormat"] = textFormat.wireObject()
        }
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "workspace_write_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let writtenObj = (root["workspaceFileWritten"] as? [String: Any]) ?? root
        return WorkspaceFileWrittenResult(
            relativePath: (writtenObj["relativePath"] as? String) ?? trimmedPath,
            version: writtenObj["version"] as? String
        )
    }

    public func deleteGitBranch(
        environmentID: String?,
        cwd: String,
        branch: String,
        force: Bool? = nil,
        threadID: String? = nil
    ) async throws -> GitDeleteBranchOutcome {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedBranch = branch.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty, !trimmedBranch.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_delete_branch requires non-empty cwd and branch.")
        }
        let panel = try resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil)
        var payload: [String: Any] = [
            "cwd": trimmedCwd,
            "branch": trimmedBranch,
        ]
        if let force { payload["force"] = force }
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine {
            payload["machine"] = remote.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "git_delete_branch",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let resObj = (root["gitDeleteBranch"] as? [String: Any]) ?? root
        return GitDeleteBranchOutcome(
            branch: (resObj["branch"] as? String) ?? trimmedBranch,
            forced: (resObj["forced"] as? Bool) ?? (force ?? false),
            deletedSHA: (resObj["deletedSha"] as? String) ?? ""
        )
    }

    public func preparePullRequestThread(
        environmentID: String?,
        cwd: String,
        reference: String,
        mode: GitPreparePullRequestMode,
        threadID: String? = nil
    ) async throws -> GitPreparePullRequestThreadOutcome {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedRef = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty, !trimmedRef.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_prepare_pull_request_thread requires non-empty cwd and reference.")
        }
        let panel = try resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil)
        var payload: [String: Any] = [
            "cwd": trimmedCwd,
            "reference": trimmedRef,
            "mode": mode.rawValue,
        ]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine {
            payload["machine"] = remote.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "git_prepare_pull_request_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let prepObj = (root["gitPreparePullRequestThread"] as? [String: Any]) ?? root
        let prObj = (prepObj["pullRequest"] as? [String: Any]) ?? [:]
        let summary = GitResolvedPullRequestSummary(
            number: LiveGoatCoreClientProjections.uint64Value(prObj["number"]).map(Int.init) ?? 0,
            title: (prObj["title"] as? String) ?? "",
            url: (prObj["url"] as? String) ?? "",
            baseBranch: (prObj["baseBranch"] as? String) ?? "",
            headBranch: (prObj["headBranch"] as? String) ?? "",
            state: (prObj["state"] as? String) ?? "open"
        )
        return GitPreparePullRequestThreadOutcome(
            pullRequest: summary,
            branch: (prepObj["branch"] as? String) ?? summary.headBranch,
            worktreePath: prepObj["worktreePath"] as? String,
            isOnPullRequestHead: (prepObj["isOnPullRequestHead"] as? Bool) ?? false
        )
    }

    public func refreshVcsUpstream(
        environmentID: String?,
        cwd: String,
        threadID: String? = nil,
        includePR: Bool? = nil,
        includeBranchChanges: Bool? = nil
    ) async throws -> ThreadGitStatusSummary {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "vcs_refresh_upstream requires non-empty cwd.")
        }
        let panel = try resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil)
        var payload: [String: Any] = ["cwd": trimmedCwd]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let includePR { payload["includePr"] = includePR }
        if let includeBranchChanges { payload["includeBranchChanges"] = includeBranchChanges }
        if let remote = panel.remoteMachine {
            payload["machine"] = remote.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "vcs_refresh_upstream",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let statusObj = (root["gitStatus"] as? [String: Any]) ?? root
        let workingTree = statusObj["workingTree"] as? [String: Any]
        let files = (workingTree?["files"] as? [[String: Any]]) ?? []
        let prObj = statusObj["pr"] as? [String: Any]
        let openPR: ThreadOpenChangeRequest? = {
            guard let prObj,
                  (prObj["state"] as? String)?.lowercased() == "open",
                  let number = LiveGoatCoreClientProjections.uint64Value(prObj["number"]).map(Int.init),
                  let url = prObj["url"] as? String, !url.isEmpty else {
                return nil
            }
            return ThreadOpenChangeRequest(number: number, url: url)
        }()
        let providerObj = statusObj["sourceControlProvider"] as? [String: Any]
        let provider = ((providerObj?["kind"] as? String) ?? (statusObj["provider"] as? String) ?? "").lowercased()
        let terminology: ChangeRequestTerminology = switch provider {
        case "gitlab": .mergeRequest
        case "unknown", "": .changeRequest
        default: .pullRequest
        }
        let hasWorkingTreeChanges = (statusObj["hasWorkingTreeChanges"] as? Bool)
            ?? (workingTree?["hasChanges"] as? Bool)
            ?? !files.isEmpty
        return ThreadGitStatusSummary(
            isRepo: (statusObj["isRepo"] as? Bool) ?? true,
            refName: statusObj["refName"] as? String ?? statusObj["branch"] as? String,
            hasWorkingTreeChanges: hasWorkingTreeChanges,
            changedFileCount: files.count,
            aheadCount: LiveGoatCoreClientProjections.uint64Value(statusObj["aheadCount"]).map(Int.init) ?? 0,
            behindCount: LiveGoatCoreClientProjections.uint64Value(statusObj["behindCount"]).map(Int.init) ?? 0,
            aheadOfDefaultCount: LiveGoatCoreClientProjections.uint64Value(statusObj["aheadOfDefaultCount"]).map(Int.init),
            hasUpstream: (statusObj["hasUpstream"] as? Bool) ?? false,
            hasPrimaryRemote: (statusObj["hasPrimaryRemote"] as? Bool) ?? true,
            isDefaultRef: (statusObj["isDefaultRef"] as? Bool) ?? false,
            openChangeRequest: openPR,
            terminology: terminology,
            canCreateChangeRequest: !provider.isEmpty && provider != "unknown"
        )
    }

    public func loadWorkspaceGitStatus(
        environmentID: String?,
        cwd: String,
        threadID: String? = nil
    ) async throws -> WorkspaceGitStatusSnapshot {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "workspace_git_status requires non-empty cwd.")
        }
        let panel = try resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil)
        var payload: [String: Any] = ["cwd": trimmedCwd]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine {
            payload["machine"] = remote.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "workspace_git_status",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let statusObj = (root["workspaceGitStatus"] as? [String: Any]) ?? root
        let rawEntries = (statusObj["entries"] as? [[String: Any]]) ?? []
        let entries: [WorkspaceGitStatusItem] = rawEntries.compactMap { item in
            guard let path = item["path"] as? String, !path.isEmpty else { return nil }
            return WorkspaceGitStatusItem(path: path, status: (item["status"] as? String) ?? "modified")
        }
        return WorkspaceGitStatusSnapshot(
            entries: entries,
            truncated: (statusObj["truncated"] as? Bool) ?? false
        )
    }

    public func searchWorkspaceContents(
        environmentID: String?,
        cwd: String,
        query: String,
        limit: Int = 100,
        caseSensitive: Bool = false,
        wholeWord: Bool = false,
        useRegex: Bool = false,
        threadID: String? = nil
    ) async throws -> WorkspaceSearchContentsSnapshot {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        // `ProjectSearchContentsInput` preserves significant whitespace; only reject empty or >256 UTF-16 units.
        guard !trimmedCwd.isEmpty, !query.isEmpty, query.utf16.count <= 256 else {
            throw GoatCoreError.rpcFailure(message: "workspace_search_contents requires non-empty cwd and query (1..=256 UTF-16 units).")
        }
        let clampedLimit = max(1, min(500, limit))
        let panel = try resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil)
        var payload: [String: Any] = [
            "input": [
                "cwd": trimmedCwd,
                "query": query,
                "limit": clampedLimit,
                "caseSensitive": caseSensitive,
                "wholeWord": wholeWord,
                "useRegex": useRegex,
            ],
        ]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine {
            payload["machine"] = remote.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "workspace_search_contents",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let searchObj = (root["workspaceSearchContents"] as? [String: Any]) ?? root
        let rawMatches = (searchObj["matches"] as? [[String: Any]]) ?? []
        let matches: [WorkspaceContentSearchMatch] = rawMatches.compactMap { item in
            guard let path = item["path"] as? String, !path.isEmpty else { return nil }
            let lineNum = LiveGoatCoreClientProjections.uint64Value(item["lineNumber"]).map(Int.init) ?? 1
            let rawRanges = (item["matchRanges"] as? [[String: Any]]) ?? []
            let ranges: [WorkspaceContentMatchRange] = rawRanges.compactMap { r in
                guard let start = LiveGoatCoreClientProjections.uint64Value(r["start"]).map(Int.init),
                      let end = LiveGoatCoreClientProjections.uint64Value(r["end"]).map(Int.init) else {
                    return nil
                }
                return WorkspaceContentMatchRange(start: start, end: end)
            }
            return WorkspaceContentSearchMatch(
                path: path,
                lineNumber: lineNum,
                lineContent: (item["lineContent"] as? String) ?? "",
                matchRanges: ranges
            )
        }
        return WorkspaceSearchContentsSnapshot(
            matches: matches,
            truncated: (searchObj["truncated"] as? Bool) ?? false,
            regexFallbackError: searchObj["regexFallbackError"] as? String
        )
    }

    /// Strips both `<env>::` and `goat2-remote:<nodeId>:` prefixes to obtain the bare host wire `threadId`.
    static func unwrapWireThreadID(_ raw: String) -> String {
        let stripped = HostScopedThreadID.rawThreadID(from: raw.trimmingCharacters(in: .whitespacesAndNewlines))
        if stripped.hasPrefix("goat2-remote:") {
            let parts = stripped.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3 {
                return String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        return stripped
    }

    /// Resolves a 1-hop-only thread target (`list_computer_use_apps`, `revoke_computer_use_app`):
    /// routes directly when the remote node is paired & connected, else fails closed without pivoting.
    func resolveDirectOneHopThreadTarget(
        threadID: String,
        operation: String
    ) throws -> (environmentID: String, wireThreadID: String) {
        let resolved = try resolveReadPageTarget(
            threadID: threadID,
            machineID: HostScopedThreadID.environmentID(from: threadID)
        )
        if let remoteNode = resolved.remoteMachineWire?["nodeId"] as? String, !remoteNode.isEmpty {
            let directEnvID: String? = lock.withLock {
                if pairedMachines[remoteNode] != nil, socketIDByEnv[remoteNode] != nil, !revokedEnvIDs.contains(remoteNode) {
                    return remoteNode
                }
                if let match = pairedMachines.values.first(where: { $0.nodeID == remoteNode }),
                   socketIDByEnv[match.environmentID] != nil,
                   !revokedEnvIDs.contains(match.environmentID) {
                    return match.environmentID
                }
                return nil
            }
            guard let directEnvID else {
                throw GoatCoreError.rpcFailure(message: "\(operation) requires direct pairing with that host.")
            }
            return (directEnvID, resolved.wireThreadID)
        }
        return (resolved.transportEnvironmentID, resolved.wireThreadID)
    }
}
