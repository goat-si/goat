import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Seam for recording transient or permanent outbox drain failures so rejected entries transition
/// to `retry_scheduled` / `failed_permanent` with Retry/Edit/Discard instead of deadlocking the outbox (S2-P0-2).
public protocol NativeOutboxFailureRecordingBridge: AnyObject, Sendable {
    /// True when the bridge implements Rust `takeReadyForDispatch` state transitions (backoff, edit locks,
    /// and stale `in_flight` recovery); `drainPendingOutbox` must never bypass it via raw `listOutbox` fallback.
    var usesNativeOutboxDispatch: Bool { get }
    func takeReadyOutboxEntries(environmentID: String, maxEntries: UInt32) throws -> (generation: UInt64, entries: [NativeOutboxEntryRecord])?
    func recordOutboxFailure(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        socketGeneration: UInt64,
        error: String,
        permanent: Bool
    ) throws
    func requeueAbortedOutboxEntry(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        socketGeneration: UInt64,
        reason: String
    ) throws
    /// When the earliest waiting retry may go again, or nil when nothing waits.
    func nextOutboxRetryDeadline(environmentID: String) throws -> UInt64?
}

public extension NativeOutboxFailureRecordingBridge {
    var usesNativeOutboxDispatch: Bool { false }
    func nextOutboxRetryDeadline(environmentID: String) throws -> UInt64? { nil }
    func takeReadyOutboxEntries(environmentID: String, maxEntries: UInt32) throws -> (generation: UInt64, entries: [NativeOutboxEntryRecord])? {
        nil
    }
    func requeueAbortedOutboxEntry(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        socketGeneration: UInt64,
        reason: String
    ) throws {
        try recordOutboxFailure(
            entryID: entryID,
            clientRequestID: clientRequestID,
            environmentID: environmentID,
            socketGeneration: socketGeneration,
            error: reason,
            permanent: false
        )
    }
}

#if canImport(GoatClientCore)
extension UniFFINativeClientBridge: NativeOutboxFailureRecordingBridge {
    public var usesNativeOutboxDispatch: Bool { true }

    public func nextOutboxRetryDeadline(environmentID: String) throws -> UInt64? {
        try composerOutbox.nextRetryDeadlineMs(environmentId: environmentID)
    }

    public func takeReadyOutboxEntries(environmentID: String, maxEntries: UInt32) throws -> (generation: UInt64, entries: [NativeOutboxEntryRecord])? {
        let now = LiveGoatCoreClient.outboxNowMs()
        let gen = lock.withLock {
            Self.resolvedOutboxDispatchGeneration(
                environmentID: environmentID,
                activeSocketID: socketFence.activeSocketByEnv[environmentID],
                attachmentEpochsBySocket: socketFence.attachmentEpochsBySocket,
                latestEpochByEnv: socketFence.latestAttachmentEpochByEnv
            )
        }
        let taken = try composerOutbox.takeReadyForDispatch(
            environmentId: environmentID,
            socketGeneration: gen,
            nowMs: now,
            maxEntries: maxEntries
        )
        var supported: [NativeOutboxEntryRecord] = []
        supported.reserveCapacity(taken.count)
        for item in taken {
            if item.kind == .threadMessage || item.kind == .offlineApproval {
                supported.append(Self.mapOutboxEntry(item))
            } else {
                // Never abandon non-thread outbox kinds (e.g. botMessage/triageAction) in InFlight.
                _ = try? composerOutbox.recordTransientFailure(
                    clientRequestId: item.clientRequestId,
                    socketGeneration: gen,
                    error: "Deferred unsupported outbox entry kind during thread drain",
                    nowMs: now
                )
            }
        }
        return (generation: gen, entries: supported)
    }

    public func recordOutboxFailure(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        socketGeneration: UInt64,
        error: String,
        permanent: Bool
    ) throws {
        _ = (entryID, environmentID)
        let now = LiveGoatCoreClient.outboxNowMs()
        if permanent {
            _ = try composerOutbox.recordPermanentFailure(
                clientRequestId: clientRequestID,
                socketGeneration: socketGeneration,
                error: error,
                nowMs: now
            )
        } else {
            _ = try composerOutbox.recordTransientFailure(
                clientRequestId: clientRequestID,
                socketGeneration: socketGeneration,
                error: error,
                nowMs: now
            )
        }
    }
}
#endif

/// One pending outbox retry per client and machine.
final class LiveOutboxRetryTimers: @unchecked Sendable {
    static let shared = LiveOutboxRetryTimers()
    private struct Key: Hashable { let client: ObjectIdentifier; let environmentID: String }
    private let lock = NSLock()
    private var timers: [Key: DispatchWorkItem] = [:]

    func arm(client: LiveGoatCoreClient, environmentID: String, afterMs: UInt64) {
        let key = Key(client: ObjectIdentifier(client), environmentID: environmentID)
        let work = DispatchWorkItem { [weak self, weak client] in
            self?.lock.withLock { _ = self?.timers.removeValue(forKey: key) }
            guard let client else { return }
            Task.detached(priority: .userInitiated) { await client.drainPendingOutbox(environmentID: environmentID) }
        }
        lock.withLock {
            timers[key]?.cancel()
            timers[key] = work
        }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + .milliseconds(Int(afterMs)), execute: work)
    }

    func cancel(client: LiveGoatCoreClient, environmentID: String) {
        let key = Key(client: ObjectIdentifier(client), environmentID: environmentID)
        lock.withLock { timers.removeValue(forKey: key) }?.cancel()
    }
}

extension String {
    /// Trims leading/trailing whitespace and newlines, returning `nil` when blank.
    var trimmedNonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

extension LiveGoatCoreClient {
    public var servesPendingNewThreadCreations: Bool { true }
    static func outboxNowMs() -> UInt64 { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) }

    #if canImport(GoatClientCore)
    var nativeComposerOutboxHandle: ComposerOutboxHandle? { (bridge as? UniFFINativeClientBridge)?.composerOutbox }

    static func mapFfiOutboxEntry(_ e: FfiOutboxEntry) -> NativeOutboxEntryRecord {
        UniFFINativeClientBridge.mapOutboxEntry(e)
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
        guard let environmentID, let retrying = bridge as? any NativeOutboxFailureRecordingBridge else { return nil }
        return try retrying.nextOutboxRetryDeadline(environmentID: environmentID)
    }

    /// Sends a message that waits for its retry again on the socket that is already open. Without it a retry only ran when
    /// the socket was replaced. Runs after every drain; a drain that leaves nothing waiting clears the timer.
    func armOutboxRetryTimer(environmentID envID: String) {
        let deadline = try? nextOutboxRetryDeadlineMs(environmentID: envID)
        let retriesApproval = (try? bridge.listOutbox(environmentID: envID, scopeID: ""))?.contains(where: Self.isFailedApproval) == true
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }), deadline != nil || retriesApproval else {
            LiveOutboxRetryTimers.shared.cancel(client: self, environmentID: envID)
            return
        }
        let now = Self.outboxNowMs()
        // A deadline that has passed right after a drain means something else holds the message back, such as an open edit.
        var waitMs = deadline.map { $0 > now ? $0 - now + 20 : 5_000 } ?? .max
        if retriesApproval { waitMs = min(waitMs, 60_000) }
        LiveOutboxRetryTimers.shared.arm(client: self, environmentID: envID, afterMs: min(waitMs, 300_000))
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
            if LiveRemovedMachines.shared.contains(client: self, environmentID: envID),
               lock.withLock({ pairedMachines[envID] == nil }) { discardOutbox(environmentID: envID) }
            if lock.withLock({ outboxDrainInFlightByEnv.remove(envID); return outboxDrainPendingByEnv.remove(envID) != nil }) {
                Task.detached(priority: .userInitiated) { [weak self] in await self?.drainPendingOutbox(environmentID: envID) }
            } else {
                armOutboxRetryTimer(environmentID: envID)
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
        do { rawEntries = settleStaleApprovals(in: try requeueFailedApprovals(environmentID: envID)) }
        catch { GoatCoreLog.warning("drainPendingOutbox listOutbox failed env=\(envID): \(error)"); return }
        hydrateOutboxScopesFromRecords(rawEntries)

        let failureBridge = bridge as? any NativeOutboxFailureRecordingBridge
        let usesNativeDispatch = failureBridge?.usesNativeOutboxDispatch == true
        let drainable: Set<String> = ["queued", "retry_scheduled", "pending", "ready"]
        let pending = rawEntries.filter { drainable.contains($0.status.lowercased()) }.sorted { $0.createdAtMs != $1.createdAtMs ? $0.createdAtMs < $1.createdAtMs : $0.entryID < $1.entryID }
        let hasInFlight = rawEntries.contains { $0.status.lowercased() == "in_flight" }
        if pending.isEmpty && !(usesNativeDispatch && hasInFlight) {
            if !Self.hasPendingOutboxEntries(rawEntries) { markOutboxEmptyIfUnchanged([(envID, startGen)]) }
            return
        }

        var blockedScopes = Set<String>()
        var deliveredCount = 0, settledApprovals = 0

        func requeueAborted(_ rec: NativeOutboxEntryRecord, dispatchGeneration: UInt64, reason: String) {
            guard usesNativeDispatch, let failureBridge else { return }
            try? failureBridge.requeueAbortedOutboxEntry(
                entryID: rec.entryID,
                clientRequestID: rec.clientRequestID,
                environmentID: envID,
                socketGeneration: max(1, dispatchGeneration),
                reason: reason
            )
        }

        func dispatchOne(_ rec: NativeOutboxEntryRecord, dispatchGeneration: UInt64) async -> Bool {
            let newThreadMsgID = Self.newThreadMessageID(entryID: rec.entryID)
            let method = rec.kind == .offlineApproval ? "resolve_request" : (newThreadMsgID != nil ? "start_thread" : "send_input")
            // An upload that timed out sent nothing yet.
            var hasLeft = false
            do {
                let dispatchPayload: String
                if rec.kind == .threadMessage {
                    if let obj = LiveGoatCoreClientProjections.parseJSONObject(rec.payloadJSON) {
                        dispatchPayload = try await prepareOutboxPayloadForSend(
                            environmentID: envID, threadID: (method == "send_input" && !rec.scopeID.isEmpty) ? rec.scopeID : nil,
                            payloadObj: obj, fallbackPayloadJSON: rec.payloadJSON, entryID: rec.entryID, expectedAttachmentPathCount: rec.attachmentPathCount
                        ).paramsJSON
                    } else if rec.attachmentPathCount > 0 {
                        throw GoatCoreError.rpcFailure(message: "Queued message attachments could not be recovered after restart.")
                    } else {
                        dispatchPayload = rec.payloadJSON
                    }
                } else {
                    dispatchPayload = rec.payloadJSON
                }

                hasLeft = true
                let rpcJSON = rec.kind == .offlineApproval
                    ? try await performCanonicalRPCWithStructuredError(environmentID: envID, method: method, paramsJSON: dispatchPayload, clientRequestID: rec.clientRequestID)
                    : try await performCanonicalRPC(environmentID: envID, method: method, paramsJSON: dispatchPayload, clientRequestID: rec.clientRequestID)
                do { try bridge.ackOutboxDelivered(clientRequestID: rec.clientRequestID) } catch { _ = try? bridge.cancelOutbox(entryID: rec.entryID) }
                Self.removeLocalOutboxAttachmentPaths(for: rec.entryID)
                deliveredCount += 1
                if let msgID = newThreadMsgID {
                    let o = LiveGoatCoreClientProjections.parseJSONObject(rpcJSON)
                    let tid = (o?["threadId"] as? String) ?? ((o?["thread"] as? [String: Any])?["threadId"] as? String) ?? rec.scopeID
                    lock.withLock { newThreadEnqueuedByMessageID[msgID] = GoatThreadRef(environmentId: envID, threadId: tid) }
                    notifyPendingOutboxChanged(environmentID: envID, threadID: tid, isNewThreadCreation: true)
                } else {
                    lock.withLock { _ = outboxScopeByEntryID.removeValue(forKey: rec.entryID) }
                    notifyPendingOutboxChanged(environmentID: envID, threadID: rec.scopeID, isNewThreadCreation: false)
                    if !rec.scopeID.isEmpty { notifyThreadChanged(environmentID: envID, rawThreadID: rec.scopeID) }
                }
                return true
            } catch GoatCoreError.environmentOffline {
                requeueAborted(rec, dispatchGeneration: dispatchGeneration, reason: "Environment disconnected before delivery ack")
                return false
            } catch is CancellationError {
                requeueAborted(rec, dispatchGeneration: dispatchGeneration, reason: "Outbox dispatch cancelled before delivery ack")
                return false
            } catch {
                // The outbox keeps this text, so it is saved in English and translated where it is shown.
                let isUnanswered = hasLeft && method == "send_input" && Self.mayHaveReachedHost(error)
                let errorMessage = isUnanswered
                    ? Self.uncertainDeliveryError : GoatCoreError.userFacingMessage(for: error, locale: Locale(identifier: "en"))
                let permanent = !isUnanswered
                    && (rec.kind == .offlineApproval ? Self.isApprovalRefusal(error) : Self.isPermanentOutboxDrainError(error))
                GoatCoreLog.warning("drainPendingOutbox entry=\(rec.entryID) failed permanent=\(permanent) env=\(envID): \(error)")
                if let failureBridge {
                    do {
                        try failureBridge.recordOutboxFailure(
                            entryID: rec.entryID,
                            clientRequestID: rec.clientRequestID,
                            environmentID: envID,
                            socketGeneration: max(1, dispatchGeneration),
                            error: errorMessage,
                            permanent: permanent
                        )
                    } catch {
                        GoatCoreLog.warning("drainPendingOutbox recordOutboxFailure failed entry=\(rec.entryID): \(error)")
                    }
                }
                if permanent, rec.kind == .offlineApproval, settleRefusedApproval(rec, reason: errorMessage) {
                    settledApprovals += 1
                } else if !rec.scopeID.isEmpty { blockedScopes.insert(rec.scopeID) }
                notifyPendingOutboxChanged(environmentID: envID, threadID: rec.scopeID, isNewThreadCreation: newThreadMsgID != nil)
                if newThreadMsgID == nil, !rec.scopeID.isEmpty {
                    notifyThreadChanged(environmentID: envID, rawThreadID: rec.scopeID)
                }
                return true
            }
        }

        if usesNativeDispatch, let failureBridge {
            // The core hands out the first message of each thread, so a thread with five waiting takes five rounds.
            for _ in 0..<(rawEntries.count + 4) {
                let settledBefore = deliveredCount + settledApprovals
                guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else { break }
                let batch: (generation: UInt64, entries: [NativeOutboxEntryRecord])?
                do {
                    batch = try failureBridge.takeReadyOutboxEntries(environmentID: envID, maxEntries: 32)
                } catch {
                    GoatCoreLog.warning("drainPendingOutbox takeReadyOutboxEntries failed env=\(envID): \(error)")
                    break
                }
                guard let batch, !batch.entries.isEmpty else { break }
                var aborted = false
                for idx in batch.entries.indices {
                    let rec = batch.entries[idx]
                    guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
                        for rem in batch.entries[idx...] {
                            requeueAborted(rem, dispatchGeneration: batch.generation, reason: "Environment disconnected before dispatch")
                        }
                        aborted = true
                        break
                    }
                    let shouldContinue = await dispatchOne(rec, dispatchGeneration: batch.generation)
                    if !shouldContinue {
                        if idx + 1 < batch.entries.count {
                            for rem in batch.entries[(idx + 1)...] {
                                requeueAborted(rem, dispatchGeneration: batch.generation, reason: "Outbox drain interrupted before dispatch")
                            }
                        }
                        aborted = true
                        break
                    }
                }
                if aborted || (deliveredCount + settledApprovals == settledBefore && batch.entries.count < 32) { break }
            }
        } else {
            for rec in pending {
                guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else { break }
                if !rec.scopeID.isEmpty && blockedScopes.contains(rec.scopeID) { continue }
                let shouldContinue = await dispatchOne(rec, dispatchGeneration: max(1, startGen))
                if !shouldContinue { break }
            }
        }
        if deliveredCount > 0 { notifyWorkspaceChanged() }
        if let listed = try? bridge.listOutbox(environmentID: envID, scopeID: "") {
            // What waited behind an approval that the core dropped goes in one more pass.
            let rem = settleStaleApprovals(in: listed)
            if rem.count < listed.count { lock.withLock { _ = outboxDrainPendingByEnv.insert(envID) } }
            hydrateOutboxScopesFromRecords(rem); if !Self.hasPendingOutboxEntries(rem) { markOutboxEmptyIfUnchanged([(envID, startGen)]) }
        }
    }

    static func isPermanentOutboxDrainError(_ error: any Error) -> Bool {
        if error is CancellationError { return false }
        if let urlError = error as? URLError {
            switch urlError.code {
            case .timedOut, .networkConnectionLost, .notConnectedToInternet, .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .cancelled:
                return false
            default:
                return true
            }
        }
        if let coreError = error as? GoatCoreError {
            switch coreError {
            case .environmentOffline, .transportBackpressure, .authExpired:
                return false
            case .rpcFailure(let message):
                let lower = message.lowercased()
                let transientMarkers = [
                    "timeout", "timed out", "temporarily unavailable", "unavailable",
                    "connection closed", "socket closed", "connection reset", "broken pipe",
                    "disconnected", "not connected", "rate limit", "too many requests",
                    "busy", "overloaded", "try again", "backpressure",
                    "http 408", "http 429", "http 500", "http 502", "http 503", "http 504",
                ]
                return !transientMarkers.contains(where: { lower.contains($0) })
            case .coreBindingNotAttached, .invalidPairingInput, .mcpAppRefused, .remoteOutdated:
                return true
            }
        }
        return true
    }

    /// Whether the machine decided against an approval, or the app can never send it. Only this deletes the person's answer.
    /// The host gives every refusal a reason code. An error without one says that the answer did not get there, and its text
    /// follows the app's language, so it is not read here.
    static func isApprovalRefusal(_ error: any Error) -> Bool {
        switch error {
        case let answer as LiveStructuredRPCError:
            // The hub did not reach the machine behind it, or cannot tell whether the answer got there (goat2-host-peer
            // rpc.rs, goat2-host-core remote_dispatch).
            if ["peer_unreachable", "remote_unreachable", "unknown_outcome", "outcome_unknown"].contains(answer.reason) { return false }
            return isPermanentOutboxDrainError(GoatCoreError.rpcFailure(message: "\(answer.reason): \(answer.message)"))
        case GoatCoreError.remoteOutdated:
            return true
        case GoatCoreError.rpcFailure(let message):
            // LiveHostRpcSessionCoordinator.mapRoutedRpcError: the request itself is wrong. These texts are not translated.
            return ["Request payload exceeds", "Invalid remote thread target", "Invalid target machine routing"].contains { message.hasPrefix($0) }
        default:
            return false
        }
    }

    private static func isFailedApproval(_ record: NativeOutboxEntryRecord) -> Bool {
        record.kind == .offlineApproval && ["failed", "failed_permanent"].contains(record.status.lowercased())
    }

    /// Given before its machine was paired again. The core never sends it (outbox_delivery engine.rs and dispatch.rs).
    private static func isStaleApproval(_ record: NativeOutboxEntryRecord) -> Bool {
        isFailedApproval(record) && record.lastError?.contains("tombstone floor") == true
    }

    /// Gives failed approvals new attempts, once for each drain, and returns what the outbox holds then. The core gives up
    /// after five attempts, about 15 seconds, and a machine can be away for longer. The request key stays the same, so the
    /// machine takes the answer only once, and one that refuses it answers with its reason again. While a failed approval
    /// is left, `armOutboxRetryTimer` starts a drain every minute.
    func requeueFailedApprovals(environmentID envID: String) throws -> [NativeOutboxEntryRecord] {
        let records = try bridge.listOutbox(environmentID: envID, scopeID: "")
        let failed = records.filter { Self.isFailedApproval($0) && !Self.isStaleApproval($0) }
        guard !failed.isEmpty else { return records }
        for record in failed {
            do { _ = try bridge.retryOutbox(entryID: record.entryID) }
            catch {
                GoatCoreLog.warning("Failed approval could not be queued again entry=\(record.entryID): \(error)")
                // Its machine was paired again after the last attempt.
                if String(describing: error).lowercased().contains("tombstone") { _ = settleRefusedApproval(record, reason: nil) }
            }
        }
        return try bridge.listOutbox(environmentID: envID, scopeID: "")
    }

    /// Deletes the approvals that the core will not send and returns the other entries. Nothing in the app can discard an
    /// approval, and the core sends only the first entry of each thread, so one left in place would hold back every later
    /// message of its thread.
    private func settleStaleApprovals(in records: [NativeOutboxEntryRecord]) -> [NativeOutboxEntryRecord] {
        records.filter { !Self.isStaleApproval($0) || !settleRefusedApproval($0, reason: nil) }
    }

    /// The person hears about it first: a deleted entry is the only record of their answer.
    private func settleRefusedApproval(_ record: NativeOutboxEntryRecord, reason: String?) -> Bool {
        RefusedOfflineApprovalStore.shared.record(RefusedOfflineApproval(record, reason: reason))
        do { return try bridge.cancelOutbox(entryID: record.entryID) }
        catch {
            GoatCoreLog.warning("Refused approval could not be removed entry=\(record.entryID): \(error)")
            return false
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
        guard status != "sending", status != "in_flight", status != "delivered", let r = lastError?.trimmedNonEmpty else { return nil }
        switch r {
        case "Attachment upload failed. Retry to send this message.": return .uploadRetryExhausted
        case "socket reconnected before delivery ack", "in-flight delivery lease expired before ack",
             "Environment disconnected before delivery ack": return .deliveryUncertain
        default: return .serverReason(GoatCoreErrorText.shown(r))
        }
    }
    fileprivate func pendingCreation(messageID: String, projects: [LiveProjectDetail]) throws -> NewTaskPendingCreation {
        guard let p = LiveGoatCoreClientProjections.parseJSONObject(payloadJSON), !scopeID.isEmpty else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not read a pending new thread.")) }
        let delivery: OutboxEntryStatus = switch status {
        case "queued", "retry_scheduled": .queued; case "sending", "in_flight": .sending; case "failed", "failed_permanent": .failed(GoatCoreErrorText.shown(lastError ?? ""))
        default: throw GoatCoreError.rpcFailure(message: "Unknown pending thread delivery state.")
        }
        let ws = p["workspaceStrategy"] as? [String: Any]
        // A task in a folder is queued with the folder alone.
        let pid = p["projectId"] as? String ?? (p["cwd"] as? String).map(newTaskFolderStartLocationID(path:)) ?? newTaskNoProjectStartLocationID
        return NewTaskPendingCreation(
            messageId: messageID, outboxEntryID: entryID, threadRef: GoatThreadRef(environmentId: environmentID, threadId: scopeID),
            environmentId: environmentID, projectId: pid, projectTitle: projects.first { $0.id == pid }?.title, cwd: p["cwd"] as? String,
            branch: ws?["branch"] as? String ?? ws?["baseRef"] as? String, text: p["text"] as? String ?? "",
            attachmentCount: max((p["attachments"] as? [[String: Any]])?.count ?? 0, attachmentPathCount),
            createdAt: Date(timeIntervalSince1970: Double(createdAtMs) / 1000), status: delivery, waitReason: waitReason
        )
    }
}
