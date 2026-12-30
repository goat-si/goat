import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thread-scoped host `cancel_queued` seam so host-queued inputs (`in_*`) can be cancelled directly
/// without requiring a local SQLite outbox row and with full RPC error propagation (S1-P0-3).
public protocol ThreadHostQueueCancelClient: Sendable {
    func cancelHostQueuedInput(threadID: String, machineID: String?, inputID: String) async throws
}

public struct NativeValidatedComposerDraft: Sendable, Equatable {
    public let environmentID, scopeID, text: String
    public let attachments: [NativeComposerDraftAttachmentRecord]
    public let totalAttachmentBytes, validatedAtMs: UInt64
}

private final class LocalOutboxAttachmentPathCache: @unchecked Sendable {
    static let shared = LocalOutboxAttachmentPathCache()
    private let lock = NSLock()
    private var pathsByEntryID: [String: [String]] = [:], order: [String] = []
    func record(_ paths: [String], for entryID: String) {
        lock.withLock {
            order.removeAll { $0 == entryID }
            guard !paths.isEmpty else { pathsByEntryID.removeValue(forKey: entryID); return }
            pathsByEntryID[entryID] = paths; order.append(entryID)
            if order.count > 256 { pathsByEntryID.removeValue(forKey: order.removeFirst()) }
        }
    }
    func paths(for entryID: String) -> [String] { lock.withLock { pathsByEntryID[entryID] ?? [] } }
    func remove(_ entryID: String) { lock.withLock { pathsByEntryID.removeValue(forKey: entryID); order.removeAll { $0 == entryID } } }
}

/// Outbox queueing, cold-restart retry, Rust `ComposerOutboxHandle` edit/replace/validate lifecycle, and attachment preparation.
extension LiveGoatCoreClient {
    static func encodeLocalOutboxAttachments(_ attachments: [ComposerAttachmentItem]) -> [[String: Any]] {
        attachments.map { ["id": $0.id, "fileName": $0.fileName, "mimeType": $0.mimeType, "sizeLabel": $0.sizeLabel, "localURI": $0.localURI] }
    }

    public func validateComposerDraftForSend(environmentID: String, scopeID: String, nowMs: UInt64? = nil) throws -> NativeValidatedComposerDraft {
        #if canImport(GoatClientCore)
        guard let h = nativeComposerOutboxHandle else { throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.validateDraftForSend") }
        let v = try h.validateDraftForSend(key: FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID), nowMs: nowMs ?? Self.outboxNowMs())
        return NativeValidatedComposerDraft(
            environmentID: v.key.environmentId, scopeID: v.key.scopeId, text: v.text,
            attachments: v.attachments.map { NativeComposerDraftAttachmentRecord(attachmentID: $0.attachmentId, filePath: $0.filePath, fileName: $0.fileName, mimeType: $0.mimeType, byteSize: $0.byteSize, sha256Hex: $0.sha256Hex, stagedAtMs: $0.stagedAtMs) },
            totalAttachmentBytes: v.totalAttachmentBytes, validatedAtMs: v.validatedAtMs
        )
        #else
        _ = (environmentID, scopeID, nowMs); throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.validateDraftForSend")
        #endif
    }

    public func beginEditingQueuedOutboxMessage(environmentID: String, scopeID: String, entryID: String, initialText: String, nowMs: UInt64? = nil) throws -> NativeComposerDraftRecord {
        #if canImport(GoatClientCore)
        guard let h = nativeComposerOutboxHandle else { throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.beginEditingOutboxEntry") }
        return Self.mapFfiComposerDraftState(try h.beginEditingOutboxEntry(key: FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID), entryId: entryID, initialText: initialText, nowMs: nowMs ?? Self.outboxNowMs()))
        #else
        _ = (environmentID, scopeID, entryID, initialText, nowMs); throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.beginEditingOutboxEntry")
        #endif
    }

    public func commitEditingQueuedOutboxMessage(environmentID: String, scopeID: String, editSessionID: UInt64, preserveModelSelection: Bool = true, nowMs: UInt64? = nil) throws -> (entry: NativeOutboxEntryRecord?, draftCleared: Bool) {
        #if canImport(GoatClientCore)
        guard let h = nativeComposerOutboxHandle else { throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.commitEditingOutboxEntry") }
        let o = try h.commitEditingOutboxEntry(key: FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID), editSessionId: editSessionID, preserveModelSelection: preserveModelSelection, nowMs: nowMs ?? Self.outboxNowMs())
        let (mapped, paths): (NativeOutboxEntryRecord?, [String]) = {
            switch o.enqueueOutcome {
            case .enqueued(let e): (Self.mapFfiOutboxEntry(e), e.attachmentPaths)
            case .duplicateIgnored: (nil, [])
            }
        }()
        if let mapped {
            Self.recordLocalOutboxAttachmentPaths(paths, for: mapped.entryID)
            recordTrackedOutboxEntry(mapped)
            invalidateOutboxEmptyCache(for: mapped.environmentID)
            notifyPendingOutboxChanged(environmentID: mapped.environmentID, threadID: mapped.scopeID, isNewThreadCreation: false)
        }
        return (mapped, o.draftCleared)
        #else
        _ = (environmentID, scopeID, editSessionID, preserveModelSelection, nowMs); throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.commitEditingOutboxEntry")
        #endif
    }

    public func cancelEditingQueuedOutboxMessage(environmentID: String, scopeID: String, editSessionID: UInt64, nowMs: UInt64? = nil) throws -> NativeOutboxEntryRecord? {
        #if canImport(GoatClientCore)
        guard let h = nativeComposerOutboxHandle else { throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.cancelEditingOutboxEntry") }
        return try h.cancelEditingOutboxEntry(key: FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID), editSessionId: editSessionID, nowMs: nowMs ?? Self.outboxNowMs()).map(Self.mapFfiOutboxEntry)
        #else
        _ = (environmentID, scopeID, editSessionID, nowMs); throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.cancelEditingOutboxEntry")
        #endif
    }

    public func replaceFailedOutboxMessage(entryID: String, newClientRequestID: String, newPayloadJSON: String, newAttachmentPaths: [String], nowMs: UInt64? = nil) throws -> NativeOutboxEntryRecord {
        #if canImport(GoatClientCore)
        if let h = nativeComposerOutboxHandle {
            let mapped = Self.mapFfiOutboxEntry(try h.replaceFailedOutboxEntry(entryId: entryID, newClientRequestId: newClientRequestID, newPayloadJson: newPayloadJSON, newAttachmentPaths: newAttachmentPaths, nowMs: nowMs ?? Self.outboxNowMs()))
            Self.recordLocalOutboxAttachmentPaths(newAttachmentPaths, for: mapped.entryID)
            recordTrackedOutboxEntry(mapped)
            invalidateOutboxEmptyCache(for: mapped.environmentID)
            notifyPendingOutboxChanged(environmentID: mapped.environmentID, threadID: mapped.scopeID, isNewThreadCreation: false); return mapped
        }
        #endif
        _ = nowMs
        guard let existing = try persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: nil) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message '\(entryID)' could not be replaced."))
        }
        let st = existing.status.lowercased()
        guard st == "failed" || st == "failed_permanent" else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Only failed outbox entries can be replaced."))
        }
        _ = try bridge.cancelOutbox(entryID: entryID)
        let rec: NativeOutboxEntryRecord
        do {
            rec = try bridge.enqueueOutbox(entryID: entryID, clientRequestID: newClientRequestID, environmentID: existing.environmentID, scopeID: existing.scopeID, kind: existing.kind, payloadJSON: newPayloadJSON, attachmentPaths: newAttachmentPaths)
        } catch {
            _ = try? bridge.enqueueOutbox(entryID: existing.entryID, clientRequestID: existing.clientRequestID, environmentID: existing.environmentID, scopeID: existing.scopeID, kind: existing.kind, payloadJSON: existing.payloadJSON, attachmentPaths: Self.localOutboxAttachmentPaths(for: existing.entryID))
            throw error
        }
        Self.recordLocalOutboxAttachmentPaths(newAttachmentPaths, for: rec.entryID)
        recordTrackedOutboxEntry(rec)
        invalidateOutboxEmptyCache(for: rec.environmentID)
        notifyPendingOutboxChanged(environmentID: rec.environmentID, threadID: rec.scopeID, isNewThreadCreation: false); return rec
    }

    private func recordTrackedOutboxEntry(_ record: NativeOutboxEntryRecord) {
        guard record.kind == .threadMessage, Self.newThreadMessageID(entryID: record.entryID) == nil else { return }
        lock.withLock {
            outboxScopeByEntryID[record.entryID] = (record.environmentID, record.scopeID, record.clientRequestID, record.payloadJSON)
            if outboxScopeByEntryID.count > Self.maxCachedScopedThreads {
                for k in outboxScopeByEntryID.keys.prefix(outboxScopeByEntryID.count - Self.maxCachedScopedThreads) {
                    outboxScopeByEntryID.removeValue(forKey: k)
                }
            }
        }
    }

    /// Sends what was just queued. Without this an entry queued while connected waits for the next reconnect.
    private func drainOutboxNowIfConnected(environmentID envID: String) {
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else { return }
        Task.detached(priority: .userInitiated) { [weak self] in await self?.drainPendingOutbox(environmentID: envID) }
    }

    public func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry {
        try await queueOutboxMessage(threadID: threadID, text: text, attachments: attachments, quote: nil)
    }

    public func queueOutboxMessage(
        threadID: String, text: String, attachments: [ComposerAttachmentItem], quote: GoatQuotedMessage?
    ) async throws -> OutboxMessageEntry {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID, wireTID = target.wireThreadID, cid = UUID().uuidString, eid = "outbox-\(cid)"
        var payload: [String: Any] = ["threadId": wireTID, "text": text, "mode": "followup"]
        if let m = target.remoteMachineWire { payload["machine"] = m }
        if !attachments.isEmpty { payload["attachments"] = Self.encodeLocalOutboxAttachments(attachments) }
        payload["quotedMessage"] = quote?.wireObject
        let pJSON = LiveGoatCoreClientProjections.encodeJSON(payload), paths = attachments.map(\.localURI)
        _ = try bridge.enqueueOutbox(entryID: eid, clientRequestID: cid, environmentID: envID, scopeID: wireTID, kind: .threadMessage, payloadJSON: pJSON, attachmentPaths: paths)
        Self.recordLocalOutboxAttachmentPaths(paths, for: eid)
        lock.withLock {
            outboxEmptyConfirmedEnvs.remove(envID); outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            outboxScopeByEntryID[eid] = (envID, wireTID, cid, pJSON)
            if outboxScopeByEntryID.count > Self.maxCachedScopedThreads { for k in outboxScopeByEntryID.keys.prefix(outboxScopeByEntryID.count - Self.maxCachedScopedThreads) { outboxScopeByEntryID.removeValue(forKey: k) } }
        }
        notifyPendingOutboxChanged(environmentID: envID, threadID: wireTID, isNewThreadCreation: false)
        drainOutboxNowIfConnected(environmentID: envID)
        return OutboxMessageEntry(id: eid, threadID: target.cacheScopedID, text: text, attachments: attachments, createdAt: Date(), status: .queued, quote: quote)
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        if Self.newThreadMessageID(entryID: entryID) != nil {
            guard let rec = try newThreadOutboxRecord(entryID: entryID), let creation = LiveGoatCoreClientProjections.projectOutboxEntries([rec]).first else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The pending thread is no longer available."))
            }
            guard try bridge.retryOutbox(entryID: entryID) else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message '\(entryID)' could not be retried.")) }
            invalidateOutboxEmptyCache(for: rec.environmentID); notifyPendingOutboxChanged(environmentID: rec.environmentID, threadID: creation.threadID, isNewThreadCreation: true)
            drainOutboxNowIfConnected(environmentID: rec.environmentID)
            let q = OutboxMessageEntry(id: entryID, threadID: creation.threadID, text: creation.text, attachments: creation.attachments, createdAt: creation.createdAt)
            return ThreadMessageItem(id: entryID, role: .user, authorLabel: "You", body: q.text, timestampLabel: "", isStreaming: false, createdAt: q.createdAt, localTime: .queued(q))
        }
        let tracked = lock.withLock { outboxScopeByEntryID[entryID] }
        let persisted = try persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: tracked?.environmentID)
        guard persisted != nil || tracked != nil else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message '\(entryID)' could not be retried.")) }
        let st = persisted?.status.lowercased()
        if st == "delivered" { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message '\(entryID)' was already delivered.")) }
        if st == "failed" || st == "failed_permanent" || persisted == nil {
            guard try bridge.retryOutbox(entryID: entryID) else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message '\(entryID)' could not be retried.")) }
        }
        guard let envID = persisted?.environmentID ?? tracked?.environmentID, let tid = persisted?.scopeID ?? tracked?.threadID,
              let cid = persisted?.clientRequestID ?? tracked?.clientRequestID, let pJSON = persisted?.payloadJSON ?? tracked?.payloadJSON else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Queued message '\(entryID)' could not be retried."))
        }
        invalidateOutboxEmptyCache(for: envID)
        let payloadObj = LiveGoatCoreClientProjections.parseJSONObject(pJSON) ?? [:]
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
            notifyPendingOutboxChanged(environmentID: envID, threadID: tid, isNewThreadCreation: false)
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        let (sendParams, sentAtts) = try await prepareOutboxPayloadForSend(environmentID: envID, threadID: tid, payloadObj: payloadObj, fallbackPayloadJSON: pJSON, entryID: entryID, expectedAttachmentPathCount: persisted?.attachmentPathCount ?? 0)
        let rpcJSON = try await sendInput(sendParams, requestID: cid, environmentID: envID)
        do { try bridge.ackOutboxDelivered(clientRequestID: cid) } catch { _ = try? bridge.cancelOutbox(entryID: entryID) }
        _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
        Self.removeLocalOutboxAttachmentPaths(for: entryID); notifyPendingOutboxChanged(environmentID: envID, threadID: tid, isNewThreadCreation: false)
        let now = Date()
        let inputID = LiveGoatCoreClientProjections.extractInputID(from: rpcJSON)
        var sent = ThreadMessageItem(id: inputID ?? entryID, role: .user, authorLabel: "You", body: (payloadObj["text"] as? String) ?? "", timestampLabel: "", isStreaming: false, createdAt: now, updatedAt: now, localTime: .now, attachments: sentAtts).hosted(as: inputID)
        sent.quote = GoatQuotedMessage(wire: payloadObj["quotedMessage"])
        return sent
    }

    public func cancelHostQueuedInput(threadID: String, machineID: String?, inputID: String) async throws {
        let trimmedID = inputID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty, !trimmedID.hasPrefix("outbox-") else {
            throw GoatCoreError.rpcFailure(message: "Host-queued input ID is invalid.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let envID = target.transportEnvironmentID
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        var payload: [String: Any] = ["threadId": target.wireThreadID, "inputId": trimmedID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "cancel_queued",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        _ = try? bridge.cancelOutbox(entryID: trimmedID)
        _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: trimmedID) }
        Self.removeLocalOutboxAttachmentPaths(for: trimmedID)
        notifyPendingOutboxChanged(environmentID: envID, threadID: target.wireThreadID, isNewThreadCreation: false)
        notifyThreadChanged(environmentID: envID, rawThreadID: target.wireThreadID)
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        let isNewThread = Self.newThreadMessageID(entryID: entryID) != nil
        let isLocalOnlyOutbox = entryID.hasPrefix("outbox-") || isNewThread
        let trackedBefore = lock.withLock { outboxScopeByEntryID[entryID] }
        let persistedBefore: NativeOutboxEntryRecord? = trackedBefore == nil && !isNewThread
            ? (try? persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: nil))
            : nil

        if !isLocalOnlyOutbox {
            guard let envID = trackedBefore?.environmentID ?? persistedBefore?.environmentID,
                  let tid = trackedBefore?.threadID ?? persistedBefore?.scopeID else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The queued message could not be removed."))
            }
            guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
                throw GoatCoreError.environmentOffline(environmentID: envID)
            }
            var p: [String: Any] = ["threadId": tid, "inputId": entryID]
            if let m = (trackedBefore?.payloadJSON ?? persistedBefore?.payloadJSON)
                .flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["machine"] as? [String: Any]
            {
                p["machine"] = m
            }
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "cancel_queued",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(p),
                clientRequestID: UUID().uuidString
            )
            _ = try? bridge.cancelOutbox(entryID: entryID)
            _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
            Self.removeLocalOutboxAttachmentPaths(for: entryID)
            notifyPendingOutboxChanged(environmentID: envID, threadID: tid, isNewThreadCreation: false)
            notifyThreadChanged(environmentID: envID, rawThreadID: tid)
            return
        }

        guard try bridge.cancelOutbox(entryID: entryID) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The queued message could not be removed."))
        }
        Self.removeLocalOutboxAttachmentPaths(for: entryID)
        if let msgID = Self.newThreadMessageID(entryID: entryID) {
            let ref = lock.withLock { newThreadEnqueuedByMessageID.removeValue(forKey: msgID) }
            notifyPendingOutboxChanged(environmentID: ref?.environmentId, threadID: ref?.threadId, isNewThreadCreation: true)
            return
        }
        let tracked = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
        guard let envID = tracked?.environmentID ?? persistedBefore?.environmentID,
              let tid = tracked?.threadID ?? persistedBefore?.scopeID else {
            notifyPendingOutboxChanged(environmentID: nil, threadID: nil, isNewThreadCreation: false)
            return
        }
        notifyPendingOutboxChanged(environmentID: envID, threadID: tid, isNewThreadCreation: false)
    }

    func persistedOutboxRecord(entryID: String, preferredEnvironmentID: String?) throws -> NativeOutboxEntryRecord? {
        var envIDs = lock.withLock { machineOrder }
        if let p = preferredEnvironmentID, !p.isEmpty { envIDs.removeAll { $0 == p }; envIDs.insert(p, at: 0) }
        for envID in envIDs { if let m = try bridge.listOutbox(environmentID: envID, scopeID: "").first(where: { $0.entryID == entryID }) { return m } }
        return nil
    }

    /// A queued message keeps its references as links, so that it can be edited. The host gets what a direct send gives it.
    /// Nil when there is nothing to change; a new thread's message was prepared when it was queued.
    private static func outboxWirePayload(_ payload: [String: Any], environmentID: String, entryID: String?) throws -> [String: Any]? {
        guard entryID.flatMap(newThreadMessageID(entryID:)) == nil, let text = payload["text"] as? String else { return nil }
        let node = (payload["machine"] as? [String: Any])?["nodeId"] as? String
        // The records it was queued with stay, as the text may name their targets by an address or an older marker.
        let queued = try ComposerContextWire.records(payload["contextRecords"]).map { record in
            var record = record
            record.alwaysAttach = true
            return record
        }
        let prepared = try ComposerContextWire.prepare(text, target: node ?? environmentID, records: queued)
        guard prepared.text != text else { return nil }
        var wire = payload
        wire["text"] = prepared.text
        wire["contextRecords"] = prepared.contextRecords.isEmpty ? nil : prepared.contextRecords
        return wire
    }

    func prepareOutboxPayloadForSend(
        environmentID envID: String, threadID: String?, payloadObj queuedPayload: [String: Any],
        fallbackPayloadJSON queuedJSON: String, entryID: String? = nil, expectedAttachmentPathCount: Int = 0
    ) async throws -> (paramsJSON: String, attachments: [ThreadMessageAttachment]) {
        let placed = try await placedStart(queuedPayload, transportEnvironmentID: envID)
        let wirePayload = try Self.outboxWirePayload(placed ?? queuedPayload, environmentID: envID, entryID: entryID) ?? placed
        let payloadObj = wirePayload ?? queuedPayload
        let fallbackPayloadJSON = wirePayload.map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? queuedJSON
        let containerRoots = ComposerDraftStore.ContainerRoots.current()
        func rebase(_ uri: String) -> String { ComposerDraftStore.rebaseAttachmentPath(uri, roots: containerRoots) }

        let rawList = payloadObj["attachments"] as? [[String: Any]] ?? []
        var alreadyWire: [[String: Any]] = [], sent: [ThreadMessageAttachment] = [], localToUpload: [ComposerAttachmentItem] = [], totalImgBytes: UInt64 = 0

        if !rawList.isEmpty {
            for e in rawList {
                let rawURI = (e["localURI"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                if (e["type"] as? String)?.isEmpty == false && rawURI.isEmpty, let wire = LiveGoatCoreClientProjections.decodeMessageAttachments([e]).first {
                    if wire.kind == .image { totalImgBytes = try Self.checkedImageByteTotal(totalImgBytes, adding: UInt64(max(0, wire.sizeBytes))) }
                    alreadyWire.append(e); sent.append(wire)
                } else if let dec = LiveGoatCoreClientProjections.decodeOutboxAttachments([e]).first, !dec.localURI.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    localToUpload.append(ComposerAttachmentItem(id: dec.id, fileName: dec.fileName, mimeType: dec.mimeType, sizeLabel: dec.sizeLabel, localURI: rebase(dec.localURI)))
                } else if !rawURI.isEmpty {
                    let uri = rebase(rawURI)
                    let name = ((e["fileName"] as? String) ?? (e["name"] as? String))?.trimmedNonEmpty ?? Self.resolveLocalAttachmentFileURL(from: uri).lastPathComponent.trimmedNonEmpty ?? "attachment"
                    localToUpload.append(ComposerAttachmentItem(id: (e["id"] as? String)?.trimmedNonEmpty ?? UUID().uuidString, fileName: name, mimeType: (e["mimeType"] as? String)?.trimmedNonEmpty ?? "application/octet-stream", sizeLabel: (e["sizeLabel"] as? String) ?? "", localURI: uri))
                } else { throw GoatCoreError.rpcFailure(message: "Queued attachment metadata is invalid or missing its local file path.") }
            }
        } else if expectedAttachmentPathCount > 0 {
            let paths = (entryID.map(Self.localOutboxAttachmentPaths) ?? []).compactMap(\.trimmedNonEmpty).map(rebase)
            guard paths.count >= expectedAttachmentPathCount else { throw GoatCoreError.rpcFailure(message: "Queued message attachments could not be recovered after restart.") }
            localToUpload = paths.map { ComposerAttachmentItem(id: UUID().uuidString, fileName: Self.resolveLocalAttachmentFileURL(from: $0).lastPathComponent.trimmedNonEmpty ?? "attachment", mimeType: "application/octet-stream", sizeLabel: "", localURI: $0) }
        } else { return (fallbackPayloadJSON, []) }

        guard !localToUpload.isEmpty else { return (fallbackPayloadJSON, sent) }
        guard alreadyWire.count + localToUpload.count <= Self.maxAttachmentsPerInput else { throw GoatCoreError.rpcFailure(message: "Cannot attach more than \(Self.maxAttachmentsPerInput) files in a single message.") }
        try Self.prevalidateAttachmentsForInput(localToUpload)
        let uploadTID: String? = payloadObj["machine"] == nil ? threadID?.trimmedNonEmpty : nil
        var wireAttachments = alreadyWire
        for (index, item) in localToUpload.enumerated() {
            if let wire = OutboxUploadedFiles.shared.wire(entryID: entryID, index: index, file: item), let earlier = LiveGoatCoreClientProjections.decodeMessageAttachments([wire]).first {
                if earlier.kind == .image { totalImgBytes = try Self.checkedImageByteTotal(totalImgBytes, adding: UInt64(max(0, earlier.sizeBytes))) }
                wireAttachments.append(wire); sent.append(earlier); continue
            }
            let up = try await uploadComposerAttachment(transportEnvironmentID: envID, threadID: uploadTID, attachment: item, progress: { _ in })
            if up.metadata.type == "image" { totalImgBytes = try Self.checkedImageByteTotal(totalImgBytes, adding: up.metadata.sizeBytes) }
            wireAttachments.append(up.metadata.wireDictionary())
            OutboxUploadedFiles.shared.record(up.metadata.wireDictionary(), entryID: entryID, index: index, file: item)
            sent.append(ThreadMessageAttachment(id: up.metadata.id, kind: ThreadMessageAttachmentKind(rawType: up.metadata.type), name: up.metadata.name, mimeType: up.metadata.mimeType, sizeBytes: Int(clamping: up.metadata.sizeBytes), localPreviewData: up.localPreviewData))
        }
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else { throw GoatCoreError.environmentOffline(environmentID: envID) }
        var updated = payloadObj; updated["attachments"] = wireAttachments
        return (LiveGoatCoreClientProjections.encodeJSON(updated), sent)
    }

    private static func checkedImageByteTotal(_ current: UInt64, adding bytes: UInt64) throws -> UInt64 {
        let (next, overflow) = current.addingReportingOverflow(bytes)
        guard !overflow, next <= maxImageBytesPerInput else { throw GoatCoreError.rpcFailure(message: "Attached images exceed the 80 MB per-message limit.") }
        return next
    }

    static func recordLocalOutboxAttachmentPaths(_ paths: [String], for entryID: String) { LocalOutboxAttachmentPathCache.shared.record(paths, for: entryID) }
    static func localOutboxAttachmentPaths(for entryID: String) -> [String] { LocalOutboxAttachmentPathCache.shared.paths(for: entryID) }
    static func removeLocalOutboxAttachmentPaths(for entryID: String) { LocalOutboxAttachmentPathCache.shared.remove(entryID) }
}

extension LiveGoatCoreClient: ThreadHostQueueCancelClient {}

extension CutoverGatedGoatCoreClient: ThreadHostQueueCancelClient {
    public func cancelHostQueuedInput(threadID: String, machineID: String?, inputID: String) async throws {
        try await gated("cancelling queued message") { underlying in
            if let hostCancel = underlying as? any ThreadHostQueueCancelClient {
                try await hostCancel.cancelHostQueuedInput(threadID: threadID, machineID: machineID, inputID: inputID)
            } else {
                try await underlying.cancelOutboxMessage(entryID: inputID)
            }
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadHostQueueCancelClient {
    public func cancelHostQueuedInput(threadID: String, machineID: String?, inputID: String) async throws {
        let resolved = resolveForPenPairing()
        if let hostCancel = resolved as? any ThreadHostQueueCancelClient {
            try await hostCancel.cancelHostQueuedInput(threadID: threadID, machineID: machineID, inputID: inputID)
        } else {
            try await resolved.cancelOutboxMessage(entryID: inputID)
        }
    }
}
