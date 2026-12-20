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
