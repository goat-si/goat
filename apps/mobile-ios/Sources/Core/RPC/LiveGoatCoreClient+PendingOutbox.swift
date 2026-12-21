import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension LiveGoatCoreClient {
    public var servesPendingNewThreadCreations: Bool { true }
    static func outboxNowMs() -> UInt64 { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) }

    #if canImport(GoatClientCore)
    var nativeComposerOutboxHandle: ComposerOutboxHandle? { (bridge as? UniFFINativeClientBridge)?.composerOutbox }

    static func mapFfiOutboxStatus(_ status: FfiOutboxEntryStatus) -> String {
        switch status { case .queued: "queued"; case .inFlight: "in_flight"; case .retryScheduled: "retry_scheduled"; case .failedPermanent: "failed_permanent"; case .delivered: "delivered" }
    }

    static func mapFfiOutboxEntry(_ e: FfiOutboxEntry) -> NativeOutboxEntryRecord {
        NativeOutboxEntryRecord(
            entryID: e.entryId, clientRequestID: e.clientRequestId, environmentID: e.environmentId, scopeID: e.scopeId,
            kind: e.kind == .offlineApproval ? .offlineApproval : .threadMessage, payloadJSON: e.payloadJson,
            status: mapFfiOutboxStatus(e.status), lastError: e.lastError, createdAtMs: e.createdAtMs, attachmentPathCount: e.attachmentPaths.count
        )
    }

    static func mapFfiComposerDraftState(_ s: FfiComposerDraftState) -> NativeComposerDraftRecord {
        NativeComposerDraftRecord(
            environmentID: s.key.environmentId, scopeID: s.key.scopeId, text: s.text, attachmentPaths: s.attachmentPaths, updatedAtMs: s.updatedAtMs,
            attachments: s.attachments.map { NativeComposerDraftAttachmentRecord(attachmentID: $0.attachmentId, filePath: $0.filePath, fileName: $0.fileName, mimeType: $0.mimeType, byteSize: $0.byteSize, sha256Hex: $0.sha256Hex, stagedAtMs: $0.stagedAtMs) },
            modelSelection: s.modelSelection.map { sel in
                NativeComposerModelSelection(
                    providerInstanceID: sel.providerInstanceId, modelID: sel.modelId,
                    reasoningEffort: sel.reasoningEffort.map { switch $0 { case .low: .low; case .medium: .medium; case .high: .high; case .max: .max } },
                    interactionMode: { switch sel.interactionMode { case .default: .default; case .plan: .plan; case .review: .review; case .steer: .steer } }()
                )
            },
            replyToMessageID: s.replyToMessageId, editingOutboxEntryID: s.editingOutboxEntryId, editSessionID: s.editSessionId
        )
    }
    #endif

    public func nextOutboxRetryDeadlineMs(environmentID: String? = nil) throws -> UInt64? {
        #if canImport(GoatClientCore)
        if let handle = nativeComposerOutboxHandle { return try handle.nextRetryDeadlineMs(environmentId: environmentID) }
        #endif
        _ = environmentID; return nil
    }

    public func rebasePersistedDraftAttachments(environmentID: String, scopeID: String, currentDocumentsURI: String, nowMs: UInt64? = nil) throws -> NativeComposerDraftRecord {
        #if canImport(GoatClientCore)
        guard let handle = nativeComposerOutboxHandle else { throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.rebaseDraftAttachments") }
        return Self.mapFfiComposerDraftState(try handle.rebaseDraftAttachments(key: FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID), currentDocumentsUri: currentDocumentsURI, nowMs: nowMs ?? Self.outboxNowMs()))
        #else
        _ = (environmentID, scopeID, currentDocumentsURI, nowMs)
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.rebaseDraftAttachments")
        #endif
    }

    @discardableResult
    public func rebaseOutboxAttachments(currentDocumentsURI: String, nowMs: UInt64? = nil) throws -> UInt32 {
        #if canImport(GoatClientCore)
        if let handle = nativeComposerOutboxHandle { return try handle.rebaseOutboxAttachments(currentDocumentsUri: currentDocumentsURI, nowMs: nowMs ?? Self.outboxNowMs()) }
        #endif
        _ = (currentDocumentsURI, nowMs); return 0
    }

    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        try Task.checkCancellation()
        let envsToQuery: [(envID: String, generation: UInt64)] = lock.withLock {
            machineOrder.compactMap { outboxEmptyConfirmedEnvs.contains($0) ? nil : ($0, outboxGenerationByEnv[$0] ?? 0) }
        }
        guard !envsToQuery.isEmpty else { return [] }
        var result: [NewTaskPendingCreation] = [], seen = Set<String>(), confirmedEmpty: [(String, UInt64)] = []
        for item in envsToQuery {
            try Task.checkCancellation()
            let records = try bridge.listOutbox(environmentID: item.envID, scopeID: "")
            hydrateOutboxScopesFromRecords(records)
            if !Self.hasPendingOutboxEntries(records) { confirmedEmpty.append(item) }
            let projects = frames.catalog.liveProjects(environmentID: item.envID)
            for rec in records where rec.environmentID == item.envID && rec.kind == .threadMessage {
                guard let msgID = Self.newThreadMessageID(entryID: rec.entryID), rec.status != "delivered", seen.insert(msgID).inserted else { continue }
                result.append(try rec.pendingCreation(messageID: msgID, projects: projects))
            }
        }
        markOutboxEmptyIfUnchanged(confirmedEmpty); return result
    }

    func hydrateOutboxScopeFromStoreIfNeeded(entryID: String) -> (environmentID: String, threadID: String, clientRequestID: String, payloadJSON: String)? {
        if let existing = lock.withLock({ outboxScopeByEntryID[entryID] }) { return existing }
        for envID in lock.withLock({ machineOrder }) {
            do {
                hydrateOutboxScopesFromRecords(try bridge.listOutbox(environmentID: envID, scopeID: ""))
                if let matched = lock.withLock({ outboxScopeByEntryID[entryID] }) { return matched }
            } catch { GoatCoreLog.warning("hydrateOutboxScopeFromStoreIfNeeded listOutbox failed env=\(envID): \(error)") }
        }
        return nil
    }

    func hydrateOutboxScopesFromRecords(_ records: [NativeOutboxEntryRecord]) {
        guard !records.isEmpty else { return }
        lock.withLock {
            for r in records where r.kind == .threadMessage {
                let l = r.status.lowercased()
                guard l != "delivered", l != "cancelled", Self.newThreadMessageID(entryID: r.entryID) == nil, outboxScopeByEntryID[r.entryID] == nil else { continue }
                outboxScopeByEntryID[r.entryID] = (r.environmentID, r.scopeID, r.clientRequestID, r.payloadJSON)
            }
            if outboxScopeByEntryID.count > Self.maxCachedScopedThreads {
                for key in outboxScopeByEntryID.keys.prefix(outboxScopeByEntryID.count - Self.maxCachedScopedThreads) { outboxScopeByEntryID.removeValue(forKey: key) }
            }
        }
    }

    static func newThreadMessageID(entryID: String) -> String? {
        let prefix = newThreadOutboxEntryID(messageId: "")
        guard entryID.hasPrefix(prefix) else { return nil }
        let msgID = String(entryID.dropFirst(prefix.count))
        return msgID.isEmpty ? nil : msgID
    }

    func notifyPendingOutboxChanged(environmentID: String? = nil, threadID: String? = nil, isNewThreadCreation: Bool = true) {
        guard !bridge.publishesPendingOutboxChanges else { return }
        var userInfo: [AnyHashable: Any] = [PendingOutboxNotificationKey.hasNewThreadChanges: isNewThreadCreation]
        let env = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !env.isEmpty { userInfo[PendingOutboxNotificationKey.affectedEnvironmentIDs] = [env] }
        if !tid.isEmpty {
            let raw = HostScopedThreadID.rawThreadID(from: tid)
            userInfo[PendingOutboxNotificationKey.affectedRawThreadIDs] = [raw]
            userInfo[PendingOutboxNotificationKey.affectedThreadIDs] = [env.isEmpty ? tid : HostScopedThreadID.format(environmentID: env, threadID: raw)]
        }
        NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: self, userInfo: userInfo)
    }

    func scheduleOutboxDrainOnReconnect(environmentID envID: String, socketID: String) {
        let launch: Bool = lock.withLock {
            let resolved = socketID.isEmpty ? (socketIDByEnv[envID] ?? "") : socketID
            guard !resolved.isEmpty, socketIDByEnv[envID] != nil, !revokedEnvIDs.contains(envID), lastDrainedSocketIDByEnv[envID] != resolved else { return false }
            lastDrainedSocketIDByEnv[envID] = resolved; outboxEmptyConfirmedEnvs.remove(envID)
            outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1; return true
        }
        if launch { Task.detached(priority: .userInitiated) { [weak self] in await self?.drainPendingOutbox(environmentID: envID) } }
    }

    func drainPendingOutbox(environmentID envID: String) async {
        guard lock.withLock({ if outboxDrainInFlightByEnv.contains(envID) { outboxDrainPendingByEnv.insert(envID); return false }; outboxDrainInFlightByEnv.insert(envID); return true }) else { return }
        defer {
            if lock.withLock({ outboxDrainInFlightByEnv.remove(envID); return outboxDrainPendingByEnv.remove(envID) != nil }) {
                Task.detached(priority: .userInitiated) { [weak self] in await self?.drainPendingOutbox(environmentID: envID) }
            }
        }
        let startGen = lock.withLock { outboxGenerationByEnv[envID] ?? 0 }
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else { return }
        #if canImport(GoatClientCore)
        if nativeComposerOutboxHandle != nil, let docsURI = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?.absoluteString {
            _ = try? rebaseOutboxAttachments(currentDocumentsURI: docsURI)
        }
        #endif
        let rawEntries: [NativeOutboxEntryRecord]
        do { rawEntries = try bridge.listOutbox(environmentID: envID, scopeID: "") }
        catch { GoatCoreLog.warning("drainPendingOutbox listOutbox failed env=\(envID): \(error)"); return }
        hydrateOutboxScopesFromRecords(rawEntries)

        let drainable: Set<String> = ["queued", "retry_scheduled", "pending", "ready"]
        let pending = rawEntries.filter { drainable.contains($0.status.lowercased()) }.sorted { $0.createdAtMs != $1.createdAtMs ? $0.createdAtMs < $1.createdAtMs : $0.entryID < $1.entryID }
        if pending.isEmpty { if !Self.hasPendingOutboxEntries(rawEntries) { markOutboxEmptyIfUnchanged([(envID, startGen)]) }; return }

        var blockedScopes = Set<String>(), anyDelivered = false
        for rec in pending {
            guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else { break }
            if !rec.scopeID.isEmpty && blockedScopes.contains(rec.scopeID) { continue }
            let newThreadMsgID = Self.newThreadMessageID(entryID: rec.entryID)
            let method = rec.kind == .offlineApproval ? "resolve_request" : (newThreadMsgID != nil ? "start_thread" : "send_input")
            do {
                let dispatchPayload: String
                if rec.kind == .threadMessage {
                    if let obj = LiveGoatCoreClientProjections.parseJSONObject(rec.payloadJSON) {
                        dispatchPayload = try await prepareOutboxPayloadForSend(
                            environmentID: envID, threadID: (method == "send_input" && !rec.scopeID.isEmpty) ? rec.scopeID : nil,
                            payloadObj: obj, fallbackPayloadJSON: rec.payloadJSON, entryID: rec.entryID, expectedAttachmentPathCount: rec.attachmentPathCount
                        ).paramsJSON
                    } else if rec.attachmentPathCount > 0 { throw GoatCoreError.rpcFailure(message: "Queued message attachments could not be recovered after restart.") }
                    else { dispatchPayload = rec.payloadJSON }
                } else { dispatchPayload = rec.payloadJSON }

                let rpcJSON = try await performCanonicalRPC(environmentID: envID, method: method, paramsJSON: dispatchPayload, clientRequestID: rec.clientRequestID)
                do { try bridge.ackOutboxDelivered(clientRequestID: rec.clientRequestID) } catch { _ = try? bridge.cancelOutbox(entryID: rec.entryID) }
                Self.removeLocalOutboxAttachmentPaths(for: rec.entryID); anyDelivered = true
                if let msgID = newThreadMsgID {
                    let o = LiveGoatCoreClientProjections.parseJSONObject(rpcJSON)
                    let tid = (o?["threadId"] as? String) ?? ((o?["thread"] as? [String: Any])?["threadId"] as? String) ?? rec.scopeID
                    lock.withLock { newThreadEnqueuedByMessageID[msgID] = GoatThreadRef(environmentId: envID, threadId: tid) }
                    notifyPendingOutboxChanged()
                } else {
                    lock.withLock { _ = outboxScopeByEntryID.removeValue(forKey: rec.entryID) }
                    if !rec.scopeID.isEmpty { notifyThreadChanged(environmentID: envID, rawThreadID: rec.scopeID) }
                }
            } catch GoatCoreError.environmentOffline { break }
            catch { GoatCoreLog.warning("drainPendingOutbox entry=\(rec.entryID) failed env=\(envID): \(error)"); if !rec.scopeID.isEmpty { blockedScopes.insert(rec.scopeID) } }
        }
        if anyDelivered { notifyWorkspaceChanged() }
        if let rem = try? bridge.listOutbox(environmentID: envID, scopeID: "") {
            hydrateOutboxScopesFromRecords(rem); if !Self.hasPendingOutboxEntries(rem) { markOutboxEmptyIfUnchanged([(envID, startGen)]) }
        }
    }

    private static func hasPendingOutboxEntries(_ records: [NativeOutboxEntryRecord]) -> Bool {
        records.contains { let l = $0.status.lowercased(); return l != "delivered" && l != "cancelled" }
    }
    private func markOutboxEmptyIfUnchanged(_ items: [(envID: String, generation: UInt64)]) {
        guard !items.isEmpty else { return }
        lock.withLock { for i in items where (outboxGenerationByEnv[i.envID] ?? 0) == i.generation { outboxEmptyConfirmedEnvs.insert(i.envID) } }
    }
}

extension NativeOutboxEntryRecord {
    public var waitReason: OutboxMessageWaitReason? {
        guard status != "sending", status != "in_flight", status != "delivered", let r = lastError?.nonEmptyFrameValue else { return nil }
        switch r {
        case "Attachment upload failed. Retry to send this message.": return .uploadRetryExhausted
        case "socket reconnected before delivery ack": return .deliveryUncertain
        default: return .serverReason(r)
        }
    }
    fileprivate func pendingCreation(messageID: String, projects: [LiveProjectDetail]) throws -> NewTaskPendingCreation {
        guard let p = LiveGoatCoreClientProjections.parseJSONObject(payloadJSON), !scopeID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Could not read a pending new thread.") }
        let delivery: OutboxEntryStatus = switch status {
        case "queued", "retry_scheduled": .queued; case "sending", "in_flight": .sending; case "failed", "failed_permanent": .failed(lastError ?? "")
        default: throw GoatCoreError.rpcFailure(message: "Unknown pending thread delivery state.")
        }
        let ws = p["workspaceStrategy"] as? [String: Any], pid = p["projectId"] as? String ?? newTaskNoProjectStartLocationID
        return NewTaskPendingCreation(
            messageId: messageID, outboxEntryID: entryID, threadRef: GoatThreadRef(environmentId: environmentID, threadId: scopeID),
            environmentId: environmentID, projectId: pid, projectTitle: projects.first { $0.id == pid }?.title, cwd: p["cwd"] as? String,
            branch: ws?["branch"] as? String ?? ws?["baseRef"] as? String, text: p["text"] as? String ?? "",
            attachmentCount: max((p["attachments"] as? [[String: Any]])?.count ?? 0, attachmentPathCount),
            createdAt: Date(timeIntervalSince1970: Double(createdAtMs) / 1000), status: delivery, waitReason: waitReason
        )
    }
}
