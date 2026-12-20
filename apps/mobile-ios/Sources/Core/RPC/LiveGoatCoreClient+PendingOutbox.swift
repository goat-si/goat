import Foundation

extension LiveGoatCoreClient {
    public var servesPendingNewThreadCreations: Bool { true }

    /// The message cache also contains online starts that already succeeded. Only the native
    /// outbox can tell us which creations still belong in Unsent after draft cleanup.
    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        let environments = lock.withLock { machineOrder }
        var result: [NewTaskPendingCreation] = []
        var seen = Set<String>()
        for environmentID in environments {
            let records = try bridge.listOutbox(environmentID: environmentID, scopeID: "")
            let projects = frames.catalog.liveProjects(environmentID: environmentID)
            for record in records where record.environmentID == environmentID && record.kind == .threadMessage {
                guard let messageID = Self.newThreadMessageID(entryID: record.entryID),
                      record.status != "delivered", seen.insert(messageID).inserted else { continue }
                result.append(try record.pendingCreation(messageID: messageID, projects: projects))
            }
        }
        return result
    }

    static func newThreadMessageID(entryID: String) -> String? {
        let prefix = newThreadOutboxEntryID(messageId: "")
        guard entryID.hasPrefix(prefix) else { return nil }
        let messageID = String(entryID.dropFirst(prefix.count))
        return messageID.isEmpty ? nil : messageID
    }

    func notifyPendingOutboxChanged(
        environmentID: String? = nil,
        threadID: String? = nil,
        isNewThreadCreation: Bool = true
    ) {
        guard !bridge.publishesPendingOutboxChanges else { return }
        var userInfo: [AnyHashable: Any] = [
            PendingOutboxNotificationKey.hasNewThreadChanges: isNewThreadCreation,
        ]
        let trimmedEnv = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedThread = threadID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedEnv.isEmpty {
            userInfo[PendingOutboxNotificationKey.affectedEnvironmentIDs] = [trimmedEnv]
        }
        if !trimmedThread.isEmpty {
            let rawThread = HostScopedThreadID.rawThreadID(from: trimmedThread)
            userInfo[PendingOutboxNotificationKey.affectedRawThreadIDs] = [rawThread]
            let scoped = trimmedEnv.isEmpty
                ? trimmedThread
                : HostScopedThreadID.format(environmentID: trimmedEnv, threadID: rawThread)
            userInfo[PendingOutboxNotificationKey.affectedThreadIDs] = [scoped]
        }
        NotificationCenter.default.post(
            name: .goatPendingOutboxDidChange,
            object: self,
            userInfo: userInfo
        )
    }

    // MARK: - Automatic Offline Outbox Auto-Drain on Host Reconnect (`IOS-P0-7`)

    func scheduleOutboxDrainOnReconnect(environmentID envID: String, socketID: String) {
        let shouldLaunch: Bool = lock.withLock {
            let resolvedSocket = socketID.isEmpty ? (socketIDByEnv[envID] ?? "") : socketID
            guard !resolvedSocket.isEmpty,
                  socketIDByEnv[envID] != nil,
                  !revokedEnvIDs.contains(envID) else {
                return false
            }
            guard lastDrainedSocketIDByEnv[envID] != resolvedSocket else {
                return false
            }
            lastDrainedSocketIDByEnv[envID] = resolvedSocket
            outboxEmptyConfirmedEnvs.remove(envID)
            return true
        }
        guard shouldLaunch else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            await self?.drainPendingOutbox(environmentID: envID)
        }
    }

    func drainPendingOutbox(environmentID envID: String) async {
        let acquired: Bool = lock.withLock {
            if outboxDrainInFlightByEnv.contains(envID) {
                outboxDrainPendingByEnv.insert(envID)
                return false
            }
            outboxDrainInFlightByEnv.insert(envID)
            return true
        }
        guard acquired else { return }

        defer {
            let needsFollowUp: Bool = lock.withLock {
                outboxDrainInFlightByEnv.remove(envID)
                return outboxDrainPendingByEnv.remove(envID) != nil
            }
            if needsFollowUp {
                Task.detached(priority: .userInitiated) { [weak self] in
                    await self?.drainPendingOutbox(environmentID: envID)
                }
            }
        }

        let startGen = lock.withLock { outboxGenerationByEnv[envID] ?? 0 }
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
            return
        }
        guard let rawEntries = try? bridge.listOutbox(environmentID: envID, scopeID: "") else {
            return
        }
        let drainableStatuses: Set<String> = ["queued", "retry_scheduled", "pending", "ready"]
        let pending = rawEntries
            .filter { drainableStatuses.contains($0.status.lowercased()) }
            .sorted { lhs, rhs in
                if lhs.createdAtMs != rhs.createdAtMs { return lhs.createdAtMs < rhs.createdAtMs }
                return lhs.entryID < rhs.entryID
            }

        if pending.isEmpty {
            lock.withLock {
                if (outboxGenerationByEnv[envID] ?? 0) == startGen {
                    outboxEmptyConfirmedEnvs.insert(envID)
                }
            }
            return
        }

        var blockedScopes = Set<String>()
        var anyDelivered = false
        for record in pending {
            guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
                break
            }
            if !record.scopeID.isEmpty && blockedScopes.contains(record.scopeID) {
                continue
            }
            let method: String
            let newThreadMsgID = Self.newThreadMessageID(entryID: record.entryID)
            switch record.kind {
            case .offlineApproval:
                method = "resolve_request"
            case .threadMessage:
                method = newThreadMsgID != nil ? "start_thread" : "send_input"
            }

            do {
                let rpcJSON = try await performCanonicalRPC(
                    environmentID: envID,
                    method: method,
                    paramsJSON: record.payloadJSON,
                    clientRequestID: record.clientRequestID
                )
                // On cold-restart SQLite entries, `lifetime_attempts == 0` causes Rust `ack_delivered`
                // to throw `Conflict`; fall back to `cancelOutbox(entryID:)` so delivered rows never wedge.
                do {
                    try bridge.ackOutboxDelivered(clientRequestID: record.clientRequestID)
                } catch {
                    _ = try? bridge.cancelOutbox(entryID: record.entryID)
                }
                anyDelivered = true
                if let msgID = newThreadMsgID {
                    let obj = LiveGoatCoreClientProjections.parseJSONObject(rpcJSON)
                    let resolvedTID = (obj?["threadId"] as? String)
                        ?? ((obj?["thread"] as? [String: Any])?["threadId"] as? String)
                        ?? record.scopeID
                    let ref = GoatThreadRef(environmentId: envID, threadId: resolvedTID)
                    lock.withLock { newThreadEnqueuedByMessageID[msgID] = ref }
                    notifyPendingOutboxChanged()
                } else {
                    lock.withLock { _ = outboxScopeByEntryID.removeValue(forKey: record.entryID) }
                    if !record.scopeID.isEmpty {
                        notifyThreadChanged(environmentID: envID, rawThreadID: record.scopeID)
                    }
                }
            } catch GoatCoreError.environmentOffline {
                break
            } catch {
                // Preserve per-scope FIFO order: do not send later messages in the same thread behind a failed head.
                if !record.scopeID.isEmpty {
                    blockedScopes.insert(record.scopeID)
                }
            }
        }

        if anyDelivered {
            notifyWorkspaceChanged()
        }
        if let remaining = try? bridge.listOutbox(environmentID: envID, scopeID: ""), remaining.isEmpty {
            lock.withLock {
                if (outboxGenerationByEnv[envID] ?? 0) == startGen {
                    outboxEmptyConfirmedEnvs.insert(envID)
                }
            }
        }
    }
}

extension NativeOutboxEntryRecord {
    /// The native handle retains lastError during a later dispatch. Never expose that stale
    /// reason while sending. Only the exact RN exhaustion reason identifies an upload failure.
    public var waitReason: OutboxMessageWaitReason? {
        guard status != "sending", status != "in_flight", status != "delivered",
              let reason = lastError?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty
        else { return nil }
        switch reason {
        case "Attachment upload failed. Retry to send this message.": return .uploadRetryExhausted
        case "socket reconnected before delivery ack": return .deliveryUncertain
        default: return .serverReason(reason)
        }
    }

    fileprivate func pendingCreation(
        messageID: String, projects: [LiveProjectDetail]
    ) throws -> NewTaskPendingCreation {
        guard let payload = LiveGoatCoreClientProjections.parseJSONObject(payloadJSON),
              !scopeID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Could not read a pending new thread.")
        }
        let delivery: OutboxEntryStatus
        switch status {
        case "queued", "retry_scheduled": delivery = .queued
        case "sending", "in_flight": delivery = .sending
        case "failed", "failed_permanent": delivery = .failed(lastError ?? "")
        default: throw GoatCoreError.rpcFailure(message: "Unknown pending thread delivery state.")
        }
        let workspace = payload["workspaceStrategy"] as? [String: Any]
        let projectID = payload["projectId"] as? String ?? newTaskNoProjectStartLocationID
        let attachments = payload["attachments"] as? [[String: Any]]
        return NewTaskPendingCreation(
            messageId: messageID,
            outboxEntryID: entryID,
            threadRef: GoatThreadRef(environmentId: environmentID, threadId: scopeID),
            environmentId: environmentID,
            projectId: projectID,
            projectTitle: projects.first { $0.id == projectID }?.title,
            cwd: payload["cwd"] as? String,
            branch: workspace?["branch"] as? String ?? workspace?["baseRef"] as? String,
            text: payload["text"] as? String ?? "",
            attachmentCount: max(attachments?.count ?? 0, attachmentPathCount),
            createdAt: Date(timeIntervalSince1970: Double(createdAtMs) / 1000),
            status: delivery,
            waitReason: waitReason
        )
    }
}
