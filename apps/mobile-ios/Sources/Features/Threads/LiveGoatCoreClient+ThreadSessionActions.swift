import Foundation

/// Forks into a new worktree (`ForkWorktreeOptions`, `crates/goat2-contracts/src/subscribe/cursors.rs:618`).
public struct ThreadForkWorktreeOptions: Sendable, Equatable, Hashable {
    /// Whether uncommitted files are carried; nil leaves it to the host, which carries them.
    public let includeUncommitted: Bool?

    public init(includeUncommitted: Bool? = nil) { self.includeUncommitted = includeUncommitted }

    var wireObject: [String: Any] { includeUncommitted.map { ["includeUncommitted": $0] } ?? [:] }
}

/// Fork with a choice of workspace. `worktree: nil` forks in the source thread's folder, as `ThreadSessionActionsClient` does.
public protocol ThreadForkWorktreeClient: Sendable {
    func forkThread(threadID: String, runID: String?, title: String?, worktree: ThreadForkWorktreeOptions?) async throws -> ThreadSummary
}

/// Live `ThreadSessionActionsClient` (`fork_thread`, `clear_session`, `edit_queued`)
/// and cutover/deferred forwarding conformances.
extension LiveGoatCoreClient: ThreadSessionActionsClient, ThreadForkWorktreeClient {
    public var supportsThreadSessionActions: Bool { true }

    public func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        try await forkThread(threadID: threadID, runID: runID, title: title, worktree: nil)
    }

    public func forkThread(
        threadID: String, runID: String?, title: String?, worktree: ThreadForkWorktreeOptions?
    ) async throws -> ThreadSummary {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty { payload["runId"] = runID }
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { payload["title"] = title }
        if let worktree { payload["worktree"] = worktree.wireObject }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "fork_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let forkedObj = (root["forkedThread"] as? [String: Any]) ?? (root["thread"] as? [String: Any]) ?? root
        let forkedRawID = (forkedObj["threadId"] as? String)
            ?? (forkedObj["id"] as? String)
            ?? (root["threadId"] as? String)
            ?? UUID().uuidString
        let remoteNode = (target.remoteMachineWire?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let isRemoteFork = (remoteNode?.isEmpty == false)
        let returnedRawID = isRemoteFork ? "goat2-remote:\(remoteNode!):\(forkedRawID)" : forkedRawID
        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: returnedRawID)
        if let remoteNode, !remoteNode.isEmpty {
            let peerScopedID = HostScopedThreadID.format(environmentID: remoteNode, threadID: forkedRawID)
            if let existing = frames.liveThreads().first(where: { $0.id == peerScopedID || $0.id == scopedID }) { return existing }
        } else if let existing = frames.liveThreads(environmentID: envID).first(where: { $0.id == scopedID }) {
            return existing
        }
        let remoteName = (target.remoteMachineWire?["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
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
            title: (forkedObj["title"] as? String) ?? title ?? GoatL10n.sourceText("Forked thread"),
            projectName: projectTitle, machineName: machineName, previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
            machineID: envID, projectID: parentMeta?.projectID ?? "", updatedAt: Date()
        )
    }

    public func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard target.remoteMachineWire == nil else {
            throw GoatCoreError.rpcFailure(message: "Clearing a session is only supported on the local paired host.")
        }
        let envID = target.transportEnvironmentID
        _ = try await performCanonicalRPC(
            environmentID: envID, method: "clear_session",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["threadId": target.wireThreadID, "reason": "user_clear"]),
            clientRequestID: UUID().uuidString
        )
        historyPages.clearThread(target.cacheScopedID)
        return try await loadThreadDetail(threadID: threadID, machineID: envID)
    }

    public func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        let trimmed = newText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message text cannot be empty."))
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        let wireThreadID = target.wireThreadID
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let isConnected = lock.withLock { socketIDByEnv[envID] != nil }
        let threadNode = target.remoteMachineWire?["nodeId"] as? String ?? envID
        let wireText = ComposerContextSerializer.prepareForSend(text: trimmed, currentEnvironmentID: threadNode).text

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
            // The host does not have a new thread yet, so an edit changes only the queued message.
            let isNewThread = Self.newThreadMessageID(entryID: entryID) != nil
            guard persistedRecord != nil || tracked != nil else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("That queued message is no longer pending."))
            }
            let preservedPaths = Self.localOutboxAttachmentPaths(for: entryID)
            // Uploaded files are named in the message, so only files that still have to be uploaded need their path.
            let queuedFiles = (tracked?.payloadJSON ?? persistedRecord?.payloadJSON)
                .flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["attachments"]
            let uploaded = LiveGoatCoreClientProjections.decodeOutboxAttachments(queuedFiles)
            let allUploaded = !uploaded.isEmpty && uploaded.allSatisfy { $0.localURI.isEmpty }
            if (persistedRecord?.attachmentPathCount ?? 0) > 0, preservedPaths.isEmpty, !allUploaded {
                throw GoatCoreError.rpcFailure(
                    message: GoatL10n.sourceText("Queued messages with attachments cannot be edited after restart. Cancel and resend instead.")
                )
            }
            let basePayloadJSON = tracked?.payloadJSON ?? persistedRecord?.payloadJSON
            var updatedPayload: [String: Any] = basePayloadJSON
                .flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
                ?? ["threadId": wireThreadID, "mode": "followup"]
            if isNewThread {
                updatedPayload = editedStartThreadPayload(updatedPayload, text: trimmed, environmentID: envID)
            } else {
                updatedPayload["text"] = trimmed
            }
            if let machine = target.remoteMachineWire { updatedPayload["machine"] = machine }
            let updatedJSON = LiveGoatCoreClientProjections.encodeJSON(updatedPayload)
            let scopeID = tracked?.threadID ?? persistedRecord?.scopeID ?? wireThreadID
            try await confirmEditable(threadID: threadID, entryID: entryID, environmentID: envID)
            // The outbox refuses the request ID of a message it has tried to send, so the edit is a new request.
            let clientRequestID = UUID().uuidString
            guard try bridge.cancelOutbox(entryID: entryID) else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("That queued message is no longer pending."))
            }
            do {
                _ = try bridge.enqueueOutbox(
                    entryID: entryID, clientRequestID: clientRequestID, environmentID: envID,
                    scopeID: scopeID, kind: .threadMessage, payloadJSON: updatedJSON, attachmentPaths: preservedPaths
                )
            } catch {
                try restoreQueuedMessage(
                    entryID: entryID, environmentID: envID, scopeID: scopeID,
                    payloadJSON: basePayloadJSON ?? updatedJSON, attachmentPaths: preservedPaths
                )
                throw error
            }
            invalidateOutboxEmptyCache(for: envID)
            if !isNewThread {
                lock.withLock {
                    outboxScopeByEntryID[entryID] = (
                        environmentID: envID, threadID: scopeID,
                        clientRequestID: clientRequestID, payloadJSON: updatedJSON
                    )
                }
            }
            Self.recordLocalOutboxAttachmentPaths(preservedPaths, for: entryID)
            if isConnected, !isNewThread, !entryID.hasPrefix("outbox-") {
                var rpcPayload: [String: Any] = ["threadId": wireThreadID, "inputId": entryID, "text": wireText]
                if let machine = target.remoteMachineWire { rpcPayload["machine"] = machine }
                _ = try await performCanonicalRPC(
                    environmentID: envID, method: "edit_queued",
                    paramsJSON: LiveGoatCoreClientProjections.encodeJSON(rpcPayload), clientRequestID: UUID().uuidString
                )
            }
            if isConnected { LiveOutboxRetryTimers.shared.arm(client: self, environmentID: envID, afterMs: 300) }
            notifyPendingOutboxChanged(environmentID: envID, threadID: scopeID, isNewThreadCreation: isNewThread)
            let createdAt = (persistedRecord?.createdAtMs).flatMap { $0 > 0 ? Date(timeIntervalSince1970: Double($0) / 1000.0) : nil } ?? Date()
            return OutboxMessageEntry(
                id: entryID, threadID: target.cacheScopedID, text: trimmed,
                attachments: LiveGoatCoreClientProjections.decodeOutboxAttachments(updatedPayload["attachments"]),
                createdAt: createdAt, status: .queued, quote: GoatQuotedMessage(wire: updatedPayload["quotedMessage"])
            )
        }

        guard isConnected else { throw GoatCoreError.environmentOffline(environmentID: envID) }
        var rpcPayload: [String: Any] = ["threadId": wireThreadID, "inputId": entryID, "text": wireText]
        if let machine = target.remoteMachineWire { rpcPayload["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: envID, method: "edit_queued",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(rpcPayload), clientRequestID: UUID().uuidString
        )
        notifyPendingOutboxChanged(environmentID: envID, threadID: wireThreadID, isNewThreadCreation: false)
        return OutboxMessageEntry(
            id: entryID, threadID: target.cacheScopedID, text: trimmed,
            attachments: [], createdAt: Date(), status: .queued
        )
    }

    /// Puts a message back as it was when its edit could not be queued.
    private func restoreQueuedMessage(
        entryID: String, environmentID: String, scopeID: String, payloadJSON: String, attachmentPaths: [String]
    ) throws {
        let clientRequestID = UUID().uuidString
        _ = try bridge.enqueueOutbox(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
            scopeID: scopeID, kind: .threadMessage, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
        )
        let isNewThread = Self.newThreadMessageID(entryID: entryID) != nil
        if !isNewThread {
            lock.withLock { outboxScopeByEntryID[entryID] = (environmentID, scopeID, clientRequestID, payloadJSON) }
        }
        invalidateOutboxEmptyCache(for: environmentID)
        LiveOutboxRetryTimers.shared.arm(client: self, environmentID: environmentID, afterMs: 5_000)
        notifyPendingOutboxChanged(environmentID: environmentID, threadID: scopeID, isNewThreadCreation: isNewThread)
    }
}

extension CutoverGatedGoatCoreClient: ThreadSessionActionsClient, ThreadForkWorktreeClient {
    public var supportsThreadSessionActions: Bool { true }
    private func forwardSession<T: Sendable>(_ label: String, _ op: String, _ call: @Sendable (any ThreadSessionActionsClient) async throws -> T) async throws -> T {
        try await gated(label) { underlying in
            guard let actions = underlying as? any ThreadSessionActionsClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: op)
            }
            return try await call(actions)
        }
    }
    public func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        try await forwardSession("forking thread", "forkThread") { try await $0.forkThread(threadID: threadID, runID: runID, title: title) }
    }
    public func forkThread(threadID: String, runID: String?, title: String?, worktree: ThreadForkWorktreeOptions?) async throws -> ThreadSummary {
        try await gated("forking thread") { underlying in
            guard let forking = underlying as? any ThreadForkWorktreeClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "forkThread")
            }
            return try await forking.forkThread(threadID: threadID, runID: runID, title: title, worktree: worktree)
        }
    }
    public func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        try await forwardSession("clearing thread session", "clearThreadSession") { try await $0.clearThreadSession(threadID: threadID) }
    }
    public func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        try await forwardSession("editing queued message", "editQueuedMessage") { try await $0.editQueuedMessage(threadID: threadID, entryID: entryID, newText: newText) }
    }
}

extension DeferredLiveGoatCoreClient: ThreadSessionActionsClient, ThreadForkWorktreeClient {
    var supportsThreadSessionActions: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadSessionActionsClient)?.supportsThreadSessionActions ?? false
    }
    private func sessionClient(_ op: String) throws -> any ThreadSessionActionsClient {
        guard let actions = resolveForPenPairing() as? any ThreadSessionActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: op)
        }
        return actions
    }
    func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        try await sessionClient("forkThread").forkThread(threadID: threadID, runID: runID, title: title)
    }
    func forkThread(threadID: String, runID: String?, title: String?, worktree: ThreadForkWorktreeOptions?) async throws -> ThreadSummary {
        guard let forking = resolveForPenPairing() as? any ThreadForkWorktreeClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "forkThread")
        }
        return try await forking.forkThread(threadID: threadID, runID: runID, title: title, worktree: worktree)
    }
    func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        try await sessionClient("clearThreadSession").clearThreadSession(threadID: threadID)
    }
    func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        try await sessionClient("editQueuedMessage").editQueuedMessage(threadID: threadID, entryID: entryID, newText: newText)
    }
}
