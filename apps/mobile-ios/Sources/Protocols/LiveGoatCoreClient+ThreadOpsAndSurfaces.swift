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
