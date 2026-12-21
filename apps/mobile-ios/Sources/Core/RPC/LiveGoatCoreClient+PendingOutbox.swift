import Foundation

extension LiveGoatCoreClient {
    public var servesPendingNewThreadCreations: Bool { true }

    /// The message cache also contains online starts that already succeeded. Only the native
    /// outbox can tell us which creations still belong in Unsent after draft cleanup.
    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        try Task.checkCancellation()
        let envsToQuery: [(envID: String, generation: UInt64)] = lock.withLock {
            machineOrder.compactMap { envID -> (String, UInt64)? in
                guard !outboxEmptyConfirmedEnvs.contains(envID) else { return nil }
                return (envID, outboxGenerationByEnv[envID] ?? 0)
            }
        }
        guard !envsToQuery.isEmpty else { return [] }
        var result: [NewTaskPendingCreation] = []
        var seen = Set<String>()
        var confirmedEmpty: [(envID: String, generation: UInt64)] = []
        for item in envsToQuery {
            try Task.checkCancellation()
            let environmentID = item.envID
            let records = try bridge.listOutbox(environmentID: environmentID, scopeID: "")
            hydrateOutboxScopesFromRecords(records)
            let hasAnyPending = records.contains { rec in
                let lower = rec.status.lowercased()
                return lower != "delivered" && lower != "cancelled"
            }
            if !hasAnyPending {
                confirmedEmpty.append(item)
            }
            let projects = frames.catalog.liveProjects(environmentID: environmentID)
            for record in records where record.environmentID == environmentID && record.kind == .threadMessage {
                guard let messageID = Self.newThreadMessageID(entryID: record.entryID),
                      record.status != "delivered", seen.insert(messageID).inserted else { continue }
                result.append(try record.pendingCreation(messageID: messageID, projects: projects))
            }
        }
        if !confirmedEmpty.isEmpty {
            lock.withLock {
                for item in confirmedEmpty {
                    if (outboxGenerationByEnv[item.envID] ?? 0) == item.generation {
                        outboxEmptyConfirmedEnvs.insert(item.envID)
                    }
                }
            }
        }
        return result
    }

    /// On-demand SQLite lookup populating `outboxScopeByEntryID` for `entryID` if a cold restart
    /// cleared in-memory tracking before `drainPendingOutbox` or `pendingNewThreadCreations` ran.
    func hydrateOutboxScopeFromStoreIfNeeded(
        entryID: String
    ) -> (environmentID: String, threadID: String, clientRequestID: String, payloadJSON: String)? {
        if let existing = lock.withLock({ outboxScopeByEntryID[entryID] }) {
            return existing
        }
        let environments = lock.withLock { machineOrder }
        for envID in environments {
            do {
                let records = try bridge.listOutbox(environmentID: envID, scopeID: "")
                hydrateOutboxScopesFromRecords(records)
                if let matched = lock.withLock({ outboxScopeByEntryID[entryID] }) {
                    return matched
                }
            } catch {
                GoatCoreLog.warning("hydrateOutboxScopeFromStoreIfNeeded listOutbox failed env=\(envID): \(error)")
            }
        }
        return nil
    }

    /// Re-populates `outboxScopeByEntryID` from persisted SQLite outbox entries so
    /// `retryOutboxMessage(entryID:)` works seamlessly after an app cold restart.
    func hydrateOutboxScopesFromRecords(_ records: [NativeOutboxEntryRecord]) {
        guard !records.isEmpty else { return }
        lock.withLock {
            for record in records where record.kind == .threadMessage {
                let lower = record.status.lowercased()
                guard lower != "delivered", lower != "cancelled",
                      Self.newThreadMessageID(entryID: record.entryID) == nil,
                      outboxScopeByEntryID[record.entryID] == nil else {
                    continue
                }
                outboxScopeByEntryID[record.entryID] = (
                    environmentID: record.environmentID,
                    threadID: record.scopeID,
                    clientRequestID: record.clientRequestID,
                    payloadJSON: record.payloadJSON
                )
            }
            if outboxScopeByEntryID.count > Self.maxCachedScopedThreads {
                let excess = outboxScopeByEntryID.count - Self.maxCachedScopedThreads
                for key in outboxScopeByEntryID.keys.prefix(excess) {
                    outboxScopeByEntryID.removeValue(forKey: key)
                }
            }
        }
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
            outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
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
        let rawEntries: [NativeOutboxEntryRecord]
        do {
            rawEntries = try bridge.listOutbox(environmentID: envID, scopeID: "")
        } catch {
            GoatCoreLog.warning("drainPendingOutbox listOutbox failed env=\(envID): \(error)")
            return
        }
        hydrateOutboxScopesFromRecords(rawEntries)

        let drainableStatuses: Set<String> = ["queued", "retry_scheduled", "pending", "ready"]
        let pending = rawEntries
            .filter { drainableStatuses.contains($0.status.lowercased()) }
            .sorted { lhs, rhs in
                if lhs.createdAtMs != rhs.createdAtMs { return lhs.createdAtMs < rhs.createdAtMs }
                return lhs.entryID < rhs.entryID
            }

        if pending.isEmpty {
            let hasAnyPending = rawEntries.contains { rec in
                let lower = rec.status.lowercased()
                return lower != "delivered" && lower != "cancelled"
            }
            if !hasAnyPending {
                lock.withLock {
                    if (outboxGenerationByEnv[envID] ?? 0) == startGen {
                        outboxEmptyConfirmedEnvs.insert(envID)
                    }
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
                let dispatchPayloadJSON: String
                if record.kind == .threadMessage {
                    if let payloadObj = LiveGoatCoreClientProjections.parseJSONObject(record.payloadJSON) {
                        let threadIDForUpload: String? = (method == "send_input" && !record.scopeID.isEmpty) ? record.scopeID : nil
                        dispatchPayloadJSON = try await prepareOutboxPayloadForSend(
                            environmentID: envID,
                            threadID: threadIDForUpload,
                            payloadObj: payloadObj,
                            fallbackPayloadJSON: record.payloadJSON,
                            entryID: record.entryID,
                            expectedAttachmentPathCount: record.attachmentPathCount
                        ).paramsJSON
                    } else if record.attachmentPathCount > 0 {
                        throw GoatCoreError.rpcFailure(
                            message: "Queued message attachments could not be recovered after restart."
                        )
                    } else {
                        dispatchPayloadJSON = record.payloadJSON
                    }
                } else {
                    dispatchPayloadJSON = record.payloadJSON
                }
                let rpcJSON = try await performCanonicalRPC(
                    environmentID: envID,
                    method: method,
                    paramsJSON: dispatchPayloadJSON,
                    clientRequestID: record.clientRequestID
                )
                // On cold-restart SQLite entries, `lifetime_attempts == 0` causes Rust `ack_delivered`
                // to throw `Conflict`; fall back to `cancelOutbox(entryID:)` so delivered rows never wedge.
                do {
                    try bridge.ackOutboxDelivered(clientRequestID: record.clientRequestID)
                } catch {
                    _ = try? bridge.cancelOutbox(entryID: record.entryID)
                }
                Self.removeLocalOutboxAttachmentPaths(for: record.entryID)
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
                GoatCoreLog.warning("drainPendingOutbox entry=\(record.entryID) failed env=\(envID): \(error)")
                // Preserve per-scope FIFO order: do not send later messages in the same thread behind a failed head.
                if !record.scopeID.isEmpty {
                    blockedScopes.insert(record.scopeID)
                }
            }
        }

        if anyDelivered {
            notifyWorkspaceChanged()
        }
        do {
            let remaining = try bridge.listOutbox(environmentID: envID, scopeID: "")
            hydrateOutboxScopesFromRecords(remaining)
            let hasAnyPending = remaining.contains { rec in
                let lower = rec.status.lowercased()
                return lower != "delivered" && lower != "cancelled"
            }
            if !hasAnyPending {
                lock.withLock {
                    if (outboxGenerationByEnv[envID] ?? 0) == startGen {
                        outboxEmptyConfirmedEnvs.insert(envID)
                    }
                }
            }
        } catch {
            GoatCoreLog.warning("drainPendingOutbox post-drain listOutbox failed env=\(envID): \(error)")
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
