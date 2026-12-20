import Foundation

/// Bounded process-lifetime store retaining staged attachment paths for local outbox entries so
/// `editQueuedMessage` preserves attachment URIs without modifying `LiveGoatCoreClient`'s stored properties.
private final class LocalOutboxAttachmentPathCache: @unchecked Sendable {
    static let shared = LocalOutboxAttachmentPathCache()
    private let lock = NSLock()
    private var pathsByEntryID: [String: [String]] = [:]
    private var order: [String] = []
    private let maxEntries = 256

    func record(_ paths: [String], for entryID: String) {
        lock.withLock {
            if paths.isEmpty {
                pathsByEntryID.removeValue(forKey: entryID)
                order.removeAll { $0 == entryID }
                return
            }
            pathsByEntryID[entryID] = paths
            order.removeAll { $0 == entryID }
            order.append(entryID)
            if order.count > maxEntries {
                let evicted = order.removeFirst()
                pathsByEntryID.removeValue(forKey: evicted)
            }
        }
    }

    func paths(for entryID: String) -> [String] {
        lock.withLock { pathsByEntryID[entryID] ?? [] }
    }

    func remove(_ entryID: String) {
        lock.withLock {
            pathsByEntryID.removeValue(forKey: entryID)
            order.removeAll { $0 == entryID }
        }
    }
}

/// Outbox queueing, cold-restart lookup, attachment preservation/upload on retry, and cancellation
/// for `LiveGoatCoreClient` (Threads side of `P1-5`).
extension LiveGoatCoreClient {
    static func encodeLocalOutboxAttachments(_ attachments: [ComposerAttachmentItem]) -> [[String: Any]] {
        attachments.map { item in
            [
                "id": item.id,
                "fileName": item.fileName,
                "mimeType": item.mimeType,
                "sizeLabel": item.sizeLabel,
                "localURI": item.localURI,
            ]
        }
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        let wireThreadID = target.wireThreadID
        let clientRequestID = UUID().uuidString
        let entryID = "outbox-\(clientRequestID)"
        var payload: [String: Any] = [
            "threadId": wireThreadID,
            "text": text,
            "mode": "followup",
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        if !attachments.isEmpty {
            payload["attachments"] = Self.encodeLocalOutboxAttachments(attachments)
        }
        let payloadJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let attachmentPaths = attachments.map(\.localURI)
        _ = try bridge.enqueueOutbox(
            entryID: entryID,
            clientRequestID: clientRequestID,
            environmentID: envID,
            scopeID: wireThreadID,
            kind: .threadMessage,
            payloadJSON: payloadJSON,
            attachmentPaths: attachmentPaths
        )
        Self.recordLocalOutboxAttachmentPaths(attachmentPaths, for: entryID)
        lock.withLock {
            outboxEmptyConfirmedEnvs.remove(envID)
            outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            outboxScopeByEntryID[entryID] = (
                environmentID: envID,
                threadID: wireThreadID,
                clientRequestID: clientRequestID,
                payloadJSON: payloadJSON
            )
            if outboxScopeByEntryID.count > Self.maxCachedScopedThreads {
                let excess = outboxScopeByEntryID.count - Self.maxCachedScopedThreads
                for key in outboxScopeByEntryID.keys.prefix(excess) {
                    outboxScopeByEntryID.removeValue(forKey: key)
                }
            }
        }
        notifyPendingOutboxChanged(environmentID: envID, threadID: wireThreadID, isNewThreadCreation: false)
        return OutboxMessageEntry(
            id: entryID,
            threadID: target.cacheScopedID,
            text: text,
            attachments: attachments,
            createdAt: Date(),
            status: .queued
        )
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        // Capture the original text and time before retry. The next dispatch can remove the
        // entry immediately, and a thread start must never be replayed as send_input.
        if Self.newThreadMessageID(entryID: entryID) != nil {
            guard let record = try newThreadOutboxRecord(entryID: entryID),
                  let creation = LiveGoatCoreClientProjections.projectOutboxEntries([record]).first else {
                throw GoatCoreError.rpcFailure(message: "The pending thread is no longer available.")
            }
            let retried = try bridge.retryOutbox(entryID: entryID)
            guard retried else {
                throw GoatCoreError.rpcFailure(message: "Queued message '\(entryID)' could not be retried.")
            }
            invalidateOutboxEmptyCache(for: record.environmentID)
            notifyPendingOutboxChanged(environmentID: record.environmentID, threadID: creation.threadID, isNewThreadCreation: true)
            let queued = OutboxMessageEntry(
                id: entryID, threadID: creation.threadID, text: creation.text,
                attachments: creation.attachments, createdAt: creation.createdAt
            )
            return ThreadMessageItem(
                id: entryID, role: .user, authorLabel: "You", body: queued.text, timestampLabel: "",
                isStreaming: false, createdAt: queued.createdAt, localTime: .queued(queued)
            )
        }

        let tracked = lock.withLock { outboxScopeByEntryID[entryID] }
        let persisted = try persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: tracked?.environmentID)

        if persisted == nil && tracked == nil {
            throw GoatCoreError.rpcFailure(message: "Queued message '\(entryID)' could not be retried.")
        }

        let persistedStatus = persisted?.status.lowercased()
        if persistedStatus == "delivered" {
            throw GoatCoreError.rpcFailure(message: "Queued message '\(entryID)' was already delivered.")
        }
        // Rust `retry_failed_outbox_entry` only transitions `FailedPermanent` -> `Queued`; already-queued
        // rows survive cold restart ready to dispatch directly without failing a status precondition.
        if persistedStatus == "failed" || persistedStatus == "failed_permanent" || persisted == nil {
            let retried = try bridge.retryOutbox(entryID: entryID)
            guard retried else {
                throw GoatCoreError.rpcFailure(message: "Queued message '\(entryID)' could not be retried.")
            }
        }

        guard let envID = tracked?.environmentID ?? persisted?.environmentID,
              let threadID = tracked?.threadID ?? persisted?.scopeID,
              let clientRequestID = tracked?.clientRequestID ?? persisted?.clientRequestID,
              let payloadJSON = tracked?.payloadJSON ?? persisted?.payloadJSON else {
            throw GoatCoreError.rpcFailure(message: "Queued message '\(entryID)' could not be retried.")
        }

        invalidateOutboxEmptyCache(for: envID)
        let payloadObj = LiveGoatCoreClientProjections.parseJSONObject(payloadJSON) ?? [:]
        let body = (payloadObj["text"] as? String) ?? ""

        let isConnected = lock.withLock {
            socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID)
        }
        guard isConnected else {
            notifyPendingOutboxChanged(environmentID: envID, threadID: threadID, isNewThreadCreation: false)
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }

        let (sendParamsJSON, sentAttachments) = try await prepareOutboxPayloadForSend(
            environmentID: envID,
            threadID: threadID,
            payloadObj: payloadObj,
            fallbackPayloadJSON: payloadJSON,
            entryID: entryID,
            expectedAttachmentPathCount: persisted?.attachmentPathCount ?? 0
        )

        let rpcJSON = try await performCanonicalRPC(
            environmentID: envID,
            method: "send_input",
            paramsJSON: sendParamsJSON,
            clientRequestID: clientRequestID
        )
        // On cold-restart SQLite entries, Rust `ack_delivered` throws Conflict (`lifetime_attempts == 0`);
        // fall back to `cancelOutbox(entryID:)` so delivered rows never wedge.
        do {
            try bridge.ackOutboxDelivered(clientRequestID: clientRequestID)
        } catch {
            _ = try? bridge.cancelOutbox(entryID: entryID)
        }
        _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
        Self.removeLocalOutboxAttachmentPaths(for: entryID)
        notifyPendingOutboxChanged(environmentID: envID, threadID: threadID, isNewThreadCreation: false)

        let resolvedID = LiveGoatCoreClientProjections.extractInputID(from: rpcJSON) ?? entryID
        let now = Date()
        return ThreadMessageItem(
            id: resolvedID,
            role: .user,
            authorLabel: "You",
            body: body,
            timestampLabel: "",
            isStreaming: false,
            createdAt: now,
            updatedAt: now,
            localTime: .now,
            attachments: sentAttachments
        )
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        let trackedBeforeCancel = lock.withLock { outboxScopeByEntryID[entryID] }
        let persistedBeforeCancel: NativeOutboxEntryRecord? = trackedBeforeCancel == nil && Self.newThreadMessageID(entryID: entryID) == nil
            ? (try? persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: nil))
            : nil
        guard try bridge.cancelOutbox(entryID: entryID) else {
            throw GoatCoreError.rpcFailure(message: "The queued message could not be removed.")
        }
        Self.removeLocalOutboxAttachmentPaths(for: entryID)
        if let messageID = Self.newThreadMessageID(entryID: entryID) {
            let ref = lock.withLock { newThreadEnqueuedByMessageID.removeValue(forKey: messageID) }
            notifyPendingOutboxChanged(environmentID: ref?.environmentId, threadID: ref?.threadId, isNewThreadCreation: true)
            return
        }
        let tracked = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
        let envID = tracked?.environmentID ?? persistedBeforeCancel?.environmentID
        let threadID = tracked?.threadID ?? persistedBeforeCancel?.scopeID
        let payloadJSON = tracked?.payloadJSON ?? persistedBeforeCancel?.payloadJSON
        if let envID, let threadID {
            notifyPendingOutboxChanged(environmentID: envID, threadID: threadID, isNewThreadCreation: false)
            if lock.withLock({ socketIDByEnv[envID] != nil }) {
                var cancelPayload: [String: Any] = [
                    "threadId": threadID,
                    "inputId": entryID,
                ]
                if let payloadJSON,
                   let parsed = LiveGoatCoreClientProjections.parseJSONObject(payloadJSON),
                   let machine = parsed["machine"] as? [String: Any] {
                    cancelPayload["machine"] = machine
                }
                let params = LiveGoatCoreClientProjections.encodeJSON(cancelPayload)
                _ = try? await performCanonicalRPC(
                    environmentID: envID,
                    method: "cancel_queued",
                    paramsJSON: params,
                    clientRequestID: UUID().uuidString
                )
            }
        } else {
            notifyPendingOutboxChanged(environmentID: nil, threadID: nil, isNewThreadCreation: false)
        }
    }

    func persistedOutboxRecord(
        entryID: String,
        preferredEnvironmentID: String?
    ) throws -> NativeOutboxEntryRecord? {
        var envIDs = lock.withLock { machineOrder }
        if let preferred = preferredEnvironmentID, !preferred.isEmpty {
            envIDs.removeAll { $0 == preferred }
            envIDs.insert(preferred, at: 0)
        }
        for envID in envIDs {
            let entries = try bridge.listOutbox(environmentID: envID, scopeID: "")
            if let match = entries.first(where: { $0.entryID == entryID }) {
                return match
            }
        }
        return nil
    }

    /// Resolves and uploads any unstaged local attachment dictionaries inside an outbox `send_input`
    /// or `start_thread` payload into canonical wire `ChatAttachment` metadata, preserving already-uploaded
    /// wire attachments verbatim and failing closed if `expectedAttachmentPathCount > 0` cannot be recovered.
    /// Exposed `internal` so both `retryOutboxMessage` and reconnect auto-drain (`drainPendingOutbox`) share one path.
    func prepareOutboxPayloadForSend(
        environmentID envID: String,
        threadID: String?,
        payloadObj: [String: Any],
        fallbackPayloadJSON: String,
        entryID: String? = nil,
        expectedAttachmentPathCount: Int = 0
    ) async throws -> (paramsJSON: String, attachments: [ThreadMessageAttachment]) {
        let rawList = payloadObj["attachments"] as? [[String: Any]] ?? []
        var alreadyWire: [[String: Any]] = []
        var sentAttachments: [ThreadMessageAttachment] = []
        var localToUpload: [ComposerAttachmentItem] = []
        var totalUploadedImageBytes: UInt64 = 0

        if !rawList.isEmpty {
            for entry in rawList {
                let localURI = (entry["localURI"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let hasWireType = (entry["type"] as? String)?.isEmpty == false
                if hasWireType && localURI.isEmpty,
                   let decodedWire = LiveGoatCoreClientProjections.decodeMessageAttachments([entry]).first {
                    if decodedWire.kind == .image {
                        let wireBytes = UInt64(max(0, decodedWire.sizeBytes))
                        let (nextTotal, overflow) = totalUploadedImageBytes.addingReportingOverflow(wireBytes)
                        guard !overflow, nextTotal <= Self.maxImageBytesPerInput else {
                            throw GoatCoreError.rpcFailure(
                                message: "Attached images exceed the 80 MB per-message limit."
                            )
                        }
                        totalUploadedImageBytes = nextTotal
                    }
                    alreadyWire.append(entry)
                    sentAttachments.append(decodedWire)
                } else if let decoded = LiveGoatCoreClientProjections.decodeOutboxAttachments([entry]).first,
                          !decoded.localURI.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    localToUpload.append(decoded)
                } else if !localURI.isEmpty {
                    let fallbackName = URL(fileURLWithPath: Self.resolveLocalAttachmentFileURL(from: localURI).path).lastPathComponent
                    let fileName = ((entry["fileName"] as? String) ?? (entry["name"] as? String))?
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                        .nonEmptyFrameValue ?? (fallbackName.isEmpty ? "attachment" : fallbackName)
                    let mimeType = ((entry["mimeType"] as? String)?
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                        .nonEmptyFrameValue) ?? "application/octet-stream"
                    localToUpload.append(
                        ComposerAttachmentItem(
                            id: ((entry["id"] as? String)?.nonEmptyFrameValue) ?? UUID().uuidString,
                            fileName: fileName,
                            mimeType: mimeType,
                            sizeLabel: (entry["sizeLabel"] as? String) ?? "",
                            localURI: localURI
                        )
                    )
                } else {
                    throw GoatCoreError.rpcFailure(
                        message: "Queued attachment metadata is invalid or missing its local file path."
                    )
                }
            }
        } else if expectedAttachmentPathCount > 0 {
            let localPaths = (entryID.map { Self.localOutboxAttachmentPaths(for: $0) } ?? [])
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty }
            guard localPaths.count >= expectedAttachmentPathCount else {
                throw GoatCoreError.rpcFailure(
                    message: "Queued message attachments could not be recovered after restart."
                )
            }
            localToUpload.reserveCapacity(localPaths.count)
            for path in localPaths {
                let url = Self.resolveLocalAttachmentFileURL(from: path)
                let name = url.lastPathComponent.isEmpty ? "attachment" : url.lastPathComponent
                localToUpload.append(
                    ComposerAttachmentItem(
                        id: UUID().uuidString,
                        fileName: name,
                        mimeType: "application/octet-stream",
                        sizeLabel: "",
                        localURI: path
                    )
                )
            }
        } else {
            return (fallbackPayloadJSON, [])
        }

        guard !localToUpload.isEmpty else {
            return (fallbackPayloadJSON, sentAttachments)
        }

        guard alreadyWire.count + localToUpload.count <= Self.maxAttachmentsPerInput else {
            throw GoatCoreError.rpcFailure(
                message: "Cannot attach more than \(Self.maxAttachmentsPerInput) files in a single message."
            )
        }
        try Self.prevalidateAttachmentsForInput(localToUpload)
        let normalizedThreadID = threadID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let uploadThreadID: String? = payloadObj["machine"] == nil ? normalizedThreadID : nil
        var wireAttachments = alreadyWire
        wireAttachments.reserveCapacity(alreadyWire.count + localToUpload.count)

        for item in localToUpload {
            let uploaded = try await uploadComposerAttachment(
                transportEnvironmentID: envID,
                threadID: uploadThreadID,
                attachment: item,
                progress: { _ in }
            )
            if uploaded.metadata.type == "image" {
                let (nextTotal, overflow) = totalUploadedImageBytes.addingReportingOverflow(uploaded.metadata.sizeBytes)
                guard !overflow, nextTotal <= Self.maxImageBytesPerInput else {
                    throw GoatCoreError.rpcFailure(
                        message: "Attached images exceed the 80 MB per-message limit."
                    )
                }
                totalUploadedImageBytes = nextTotal
            }
            wireAttachments.append(uploaded.metadata.wireDictionary())
            sentAttachments.append(
                ThreadMessageAttachment(
                    id: uploaded.metadata.id,
                    kind: ThreadMessageAttachmentKind(rawType: uploaded.metadata.type),
                    name: uploaded.metadata.name,
                    mimeType: uploaded.metadata.mimeType,
                    sizeBytes: Int(clamping: uploaded.metadata.sizeBytes),
                    localPreviewData: uploaded.localPreviewData
                )
            )
        }

        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }

        var updatedPayload = payloadObj
        updatedPayload["attachments"] = wireAttachments
        return (LiveGoatCoreClientProjections.encodeJSON(updatedPayload), sentAttachments)
    }

    static func recordLocalOutboxAttachmentPaths(_ paths: [String], for entryID: String) {
        LocalOutboxAttachmentPathCache.shared.record(paths, for: entryID)
    }

    static func localOutboxAttachmentPaths(for entryID: String) -> [String] {
        LocalOutboxAttachmentPathCache.shared.paths(for: entryID)
    }

    static func removeLocalOutboxAttachmentPaths(for entryID: String) {
        LocalOutboxAttachmentPathCache.shared.remove(entryID)
    }
}
