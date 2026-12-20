import Foundation

/// Live Thread Chrome, Side Chat, Kept Item Output, Thread Agents, Background Work,
/// Decision History (`DecisionHistoryClientCalls`), MCP Apps (`GoatCoreMcpAppClient`),
/// and Thread Board (`GoatThreadBoardProviding`) bindings across `LiveGoatCoreClient`,
/// `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient`.
extension LiveGoatCoreClient {
    // MARK: - Side Chat (`create_side_chat`)

    public func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        var payload: [String: Any] = ["threadId": rawThreadID]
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
        let childRawID = (root["threadId"] as? String)
            ?? ((root["thread"] as? [String: Any])?["threadId"] as? String)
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
            title: (root["title"] as? String) ?? (trimmedPrompt.isEmpty ? "Side chat" : String(trimmedPrompt.prefix(60))),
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
        if let text = (itemObj["output"] as? String)
            ?? (itemObj["text"] as? String)
            ?? (itemObj["body"] as? String)
            ?? (itemObj["content"] as? String) {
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

    public func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let rawThreadID: String
        let subagentID: String
        let stopMode: String
        switch target {
        case .workflow(let threadID, let subID):
            rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
            subagentID = subID
            stopMode = "workflow"
        case .agent(let threadID, let subID):
            rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
            subagentID = subID
            stopMode = "agent"
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "subagentId": subagentID,
            "scope": stopMode,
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
                    let emitSnapshot = {
                        let roster = self.buildThreadAgentRoster(environmentID: envID, rawThreadID: rawThreadID)
                        continuation.yield(roster)
                    }
                    emitSnapshot()
                    let stream = NotificationCenter.default.notifications(named: .goatLiveWorkspaceDidChange)
                    for await _ in stream {
                        if Task.isCancelled { break }
                        emitSnapshot()
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func buildThreadAgentRoster(environmentID: String, rawThreadID: String) -> ThreadAgentRoster {
        let all = frames.liveThreads(environmentID: environmentID)
        let hostName = lock.withLock { pairedMachines[environmentID]?.displayName }
            ?? frames.hostLabel(for: environmentID)
            ?? environmentID
        let parentScoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let parent = all.first(where: { $0.id == parentScoped })
        let runStatus: AgentRunStatus = parent?.runState == .running ? .running : .completed
        let runs: [AgentRun] = parent.map {
            [AgentRun(id: "run-\(rawThreadID)", status: runStatus, ordinal: 1, startedAt: $0.updatedAt)]
        } ?? []
        return ThreadAgentRoster(
            runs: runs,
            agents: [],
            hostEnvironments: [environmentID: hostName],
            metadataByAgentID: [:],
            workflowGroups: []
        )
    }

    public func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["threadId": rawThreadID])
        _ = try await performCanonicalRPC(
            environmentID: envID,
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
                    let emit = {
                        let work = self.buildThreadBackgroundWork(environmentID: envID, rawThreadID: rawThreadID)
                        continuation.yield(work)
                    }
                    emit()
                    let stream = NotificationCenter.default.notifications(named: .goatLiveWorkspaceDidChange)
                    for await _ in stream {
                        if Task.isCancelled { break }
                        emit()
                    }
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
        let parentBusy = parent?.runState == .running
        let canOperate = frames.botSettings.snapshot(for: environmentID).canOperate(connected: true)
        return ThreadBackgroundWork(
            items: [],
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
            paramsJSON: nil,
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
        let envID = try resolveEnvironmentID(explicit: target.environmentID ?? HostScopedThreadID.environmentID(from: target.threadID))
        let rawThreadID = HostScopedThreadID.rawThreadID(from: target.threadID)
        let normalizedTarget = GoatMcpAppTarget(threadID: rawThreadID, itemID: target.itemID, environmentID: envID)
        let params = try GoatMcpAppWire.requestParams(normalizedTarget, request)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: GoatMcpAppWire.requestMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return Data((raw ?? "{}").utf8)
    }

    public func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        let envID = try resolveEnvironmentID(explicit: environmentID ?? HostScopedThreadID.environmentID(from: threadID))
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let params = GoatMcpAppWire.assetURLParams(threadID: rawThreadID, attachmentID: attachmentID)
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
        let httpReq = try makePenHttpRequest(environmentID: envID, method: "GET", path: relativeURL, timeoutMs: 30_000)
        let resp = try await bridge.penHttpFetchData(request: httpReq, maxBytes: 25 * 1024 * 1024)
        guard (200..<300).contains(resp.status) else {
            throw GoatCoreError.mcpAppRefused(reason: "asset-fetch-failed")
        }
        let cacheDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-mcp-apps", isDirectory: true)
        try FileManager.default.createDirectory(at: cacheDir, withIntermediateDirectories: true)
        let dest = cacheDir.appendingPathComponent("\(attachmentID)-\(UUID().uuidString).html")
        try resp.data.write(to: dest, options: .atomic)
        let expiresAt = Date().addingTimeInterval(300)
        return GoatMcpAppAssetURL(url: dest, expiresAt: expiresAt)
    }

    public func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        let envID = try resolveEnvironmentID(explicit: environmentID ?? HostScopedThreadID.environmentID(from: threadID))
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let params = GoatMcpAppWire.turnItemParams(threadID: rawThreadID, itemID: itemID, runID: runID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: GoatMcpAppWire.turnItemMethod,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let itemObj = (root["turnItem"] as? [String: Any]) ?? (root["item"] as? [String: Any]) ?? root
        let argsData: Data? = itemObj["arguments"].flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .fragmentsAllowed) }
        let resData: Data? = itemObj["result"].flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .fragmentsAllowed) }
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

/// Live Thread Board transport backed by `subscribe_board` and `board_action`.
public final class LiveThreadBoardService: ThreadBoardServiceProtocol, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
        let live = try await mobileLiveClient(client)
        let (envID, rawThreadID) = try live.resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let socketID = try live.requireAttachedSocket(for: envID)
        let boardID = live.frames.botSettings.boardEvents.cachedBoardID(environmentID: envID, rawThreadID: rawThreadID)
            ?? "brd_\(rawThreadID)"
        try live.bridge.subscribeTopic(
            socketID: socketID,
            environmentID: envID,
            topic: "subscribe_board",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["boardId": boardID]),
            cursor: nil
        )
        if let rawSnapshot = live.frames.botSettings.boardEvents.cachedSnapshotJSON(boardID: boardID),
           let root = LiveGoatCoreClientProjections.parseJSONObject(rawSnapshot) {
            return Self.parseBoardSnapshot(root, fallbackBoardID: boardID, threadID: threadID)
        }
        return ThreadBoardSnapshot(
            boardID: boardID,
            threadID: threadID,
            title: "Thread board",
            members: [],
            posts: [],
            channels: ["main"],
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: 0
        )
    }

    public func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        let envID = try live.resolveEnvironmentID(explicit: nil)
        let wireKind: String = switch draft.kind {
        case .update: "progress"
        case .question: "ask"
        case .urgent: "emergency"
        case .instruction: "instruction"
        case .answer: "answer"
        case .done: "done"
        }
        var action: [String: Any] = [
            "op": "post",
            "kind": wireKind,
            "text": draft.body,
            "urgent": draft.isUrgent || draft.kind == .urgent,
            "channel": draft.channel.isEmpty ? "main" : draft.channel,
        ]
        if let target = draft.targetMemberID, !target.isEmpty {
            action["to"] = [target]
        } else {
            action["broadcast"] = true
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "boardId": boardID,
            "action": action,
        ])
        let raw = try await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: params,
            clientRequestID: clientRequestID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let event = (root["event"] as? [String: Any]) ?? root
        return ThreadBoardPost(
            id: (event["eventId"] as? String) ?? (event["id"] as? String) ?? UUID().uuidString,
            seq: (event["seq"] as? Int) ?? 1,
            authorID: (event["authorMemberId"] as? String) ?? "owner",
            authorName: (event["authorAlias"] as? String) ?? "You",
            kind: draft.kind,
            body: draft.body,
            channel: draft.channel.isEmpty ? "main" : draft.channel,
            isUrgent: draft.isUrgent || draft.kind == .urgent
        )
    }

    public func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        let envID = try live.resolveEnvironmentID(explicit: nil)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "boardId": boardID,
            "action": [
                "op": "ack",
                "eventId": postID,
                "state": "resolved",
            ],
        ])
        _ = try await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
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
        let live = try await mobileLiveClient(client)
        let envID = try live.resolveEnvironmentID(explicit: nil)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "boardId": boardID,
            "action": ["op": "mark_read", "seq": seq],
        ])
        _ = try? await live.performCanonicalRPC(
            environmentID: envID,
            method: "board_action",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate> {
        guard let live = try? await mobileLiveClient(client) else {
            return AsyncStream { $0.finish() }
        }
        let rawStream = live.frames.botSettings.boardEvents.subscribe(boardID: boardID)
        return AsyncStream(bufferingPolicy: .bufferingNewest(32)) { continuation in
            let task = Task {
                for await rawJSON in rawStream {
                    guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { continue }
                    let snapshot = Self.parseBoardSnapshot(root, fallbackBoardID: boardID, threadID: "")
                    continuation.yield(.snapshotReplaced(snapshot))
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private static func parseBoardSnapshot(
        _ root: [String: Any],
        fallbackBoardID: String,
        threadID: String
    ) -> ThreadBoardSnapshot {
        let boardObj = (root["board"] as? [String: Any]) ?? root
        let id = (boardObj["boardId"] as? String) ?? fallbackBoardID
        let rawEvents = (boardObj["events"] as? [[String: Any]]) ?? (root["events"] as? [[String: Any]]) ?? []
        let posts: [ThreadBoardPost] = rawEvents.enumerated().map { idx, ev in
            let rawKind = ((ev["kind"] as? String) ?? "progress").lowercased()
            let kind: ThreadBoardPostKind = switch rawKind {
            case "ask", "question": .question
            case "emergency", "urgent": .urgent
            case "instruction": .instruction
            case "answer": .answer
            case "done": .done
            default: .update
            }
            return ThreadBoardPost(
                id: (ev["eventId"] as? String) ?? (ev["id"] as? String) ?? "ev-\(idx)",
                seq: (ev["seq"] as? Int) ?? (idx + 1),
                authorID: (ev["authorMemberId"] as? String) ?? "agent",
                authorName: (ev["authorAlias"] as? String) ?? (ev["authorMemberId"] as? String) ?? "Agent",
                kind: kind,
                body: (ev["text"] as? String) ?? (ev["body"] as? String) ?? "",
                channel: (ev["channel"] as? String) ?? "main",
                isUrgent: (ev["urgent"] as? Bool) ?? (kind == .urgent),
                isResolved: (ev["resolved"] as? Bool) ?? false
            )
        }
        let highWater = posts.map(\.seq).max() ?? 0
        return ThreadBoardSnapshot(
            boardID: id,
            threadID: (boardObj["ownerThreadId"] as? String) ?? threadID,
            title: (boardObj["title"] as? String) ?? "Thread board",
            members: [],
            posts: posts,
            channels: (boardObj["channels"] as? [String]) ?? ["main"],
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: highWater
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
