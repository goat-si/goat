import Foundation

/// Read-only wrapper around a single pre-parsed JSON object dictionary passed across Sendable boundaries.
struct PreParsedJSONObject: @unchecked Sendable {
    let dict: [String: Any]
}

extension UniFFINativeClientBridge {
    struct ExtractedRpcErrorDetail: Equatable, Sendable {
        let requestID: String
        let reason: String?
        let message: String?
    }

    static func extractRpcErrorDetail(from root: [String: Any]) -> ExtractedRpcErrorDetail? {
        guard let frameType = root["type"] as? String,
              let reqID = nonEmptyTrimmed(root["reqId"] as? String),
              !isTransportNegotiationFrame(frameType: frameType, reqID: reqID) else { return nil }
        if frameType == "command_result" {
            guard (root["ok"] as? Bool) == false, let err = root["error"] as? [String: Any] else { return nil }
            let reason = nonEmptyTrimmed(err["reason"] as? String) ?? nonEmptyTrimmed(err["code"] as? String)
            let msg = nonEmptyTrimmed(err["message"] as? String)
            return (reason != nil || msg != nil) ? ExtractedRpcErrorDetail(requestID: reqID, reason: reason, message: msg) : nil
        }
        if frameType == "error" {
            let code = nonEmptyTrimmed(root["code"] as? String)
            let msg = nonEmptyTrimmed(root["message"] as? String)
            return (code != nil || msg != nil) ? ExtractedRpcErrorDetail(requestID: reqID, reason: code, message: msg) : nil
        }
        return nil
    }

    static func extractRpcErrorDetail(from rawJSON: String) -> ExtractedRpcErrorDetail? {
        guard rawJSON.contains("\"command_result\"") || rawJSON.contains("\"error\""),
              let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        return extractRpcErrorDetail(from: root)
    }

    private static func nonEmptyTrimmed(_ value: String?) -> String? {
        guard let t = value?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty else { return nil }
        return t
    }

    static func extractRpcErrorMessage(from rawJSON: String) -> (requestID: String, message: String)? {
        guard let detail = extractRpcErrorDetail(from: rawJSON), let msg = detail.message else { return nil }
        return (detail.requestID, msg)
    }

    static func resolveRpcErrorMessage(ok: Bool, resultJSON: String?, cachedMessage: String?, errorCode: String?) -> String? {
        guard !ok else { return nil }
        if let cached = nonEmptyTrimmed(cachedMessage) { return cached }
        if let body = nonEmptyTrimmed(resultJSON) { return body }
        return errorCode.map { "RPC error \($0)" } ?? "RPC request failed"
    }

    static func formatCloseCodeDetail(_ closeCode: UInt16?) -> String? { closeCode.map { "closeCode=\($0)" } }

    static func parseSocketCloseCode(from detail: String?) -> UInt16? {
        guard let raw = nonEmptyTrimmed(detail) else { return nil }
        if let direct = UInt16(raw) { return direct }
        for token in raw.split(whereSeparator: { $0.isWhitespace || $0 == "," || $0 == ";" }) {
            let lower = token.lowercased()
            let slice: Substring? = lower.hasPrefix("closecode=") ? token.dropFirst(10) : (lower.hasPrefix("code=") ? token.dropFirst(5) : nil)
            if let slice {
                let digits = slice.prefix(while: { $0.isASCII && $0.isNumber })
                if !digits.isEmpty, let parsed = UInt16(digits) { return parsed }
            }
        }
        return nil
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

extension UniFFINativeClientBridge {
    static func mapChangeBatch(
        _ batch: FfiNativeChangeBatch,
        consumeRpcErrorDetail: ((String) -> ExtractedRpcErrorDetail?)? = nil,
        isNonAssistantStreamItem: ((String, String, String) -> Bool)? = nil
    ) -> (changes: [NativeClientChange], rpcResponseCount: UInt64, socketUpdates: [(environmentID: String, socketID: String, epoch: UInt64?)]) {
        var mapped: [NativeClientChange] = []
        var rpcResponses: UInt64 = 0
        var socketUpdates: [(environmentID: String, socketID: String, epoch: UInt64?)] = []
        mapped.reserveCapacity(batch.changes.count)
        for item in batch.changes {
            switch item {
            case .workspaceInvalidated(_, let revision):
                mapped.append(.workspaceSnapshotChanged(revision: revision))
            case .visibleThreadDelta(let envID, let threadID, let itemID, let offsetUtf16, let text, let isFinal, let revision, let streamKind, let replace, _):
                if let streamKind, !isAssistantTextStreamKind(streamKind) { continue }
                if !itemID.isEmpty, isNonAssistantStreamItem?(envID, threadID, itemID) == true { continue }
                mapped.append(.threadDeltaAvailable(
                    environmentID: envID, threadID: threadID, revision: revision,
                    itemID: itemID, offsetUTF16: replace ? 0 : offsetUtf16, text: text, isFinal: isFinal
                ))
            case .inboxSummaryUpdated(let needsYou, _, _, _, _):
                mapped.append(.inboxSummaryUpdated(needsYouCount: needsYou))
            case .outboxDelivered(let clientRequestID, _):
                mapped.append(.outboxChanged(environmentID: "", scopeID: clientRequestID))
            case .rpcResponseReceived(let envID, let reqID, _, let ok, let resultJSON, let errorCode, let errorMessage, _):
                rpcResponses &+= 1
                let cached = ok ? nil : consumeRpcErrorDetail?(reqID)
                let resolvedCode = cached?.reason ?? errorCode
                let errMsg = resolveRpcErrorMessage(ok: ok, resultJSON: resultJSON, cachedMessage: cached?.message ?? errorMessage, errorCode: resolvedCode)
                mapped.append(.rpcResponseReceived(environmentID: envID, requestID: reqID, ok: ok, resultJSON: resultJSON, errorCode: resolvedCode, errorMessage: errMsg))
            case .socketStateChanged(let envID, let socketID, let connected, let epoch, let closeCode, _):
                socketUpdates.append((environmentID: envID, socketID: socketID, epoch: connected ? epoch : nil))
                mapped.append(.socketStateChanged(environmentID: envID, socketID: socketID, state: connected ? "connected" : "disconnected", detail: formatCloseCodeDetail(closeCode)))
            case .rpcProgressReceived, .resyncRequested:
                mapped.append(.unknown(kind: "progress"))
            }
        }
        return (mapped, rpcResponses, socketUpdates)
    }

    static func mapShellSummaryV3(_ s: FfiShellSummary) -> NativeShellSummaryRecord {
        NativeShellSummaryRecord(
            totalCards: s.totalCards,
            archivedCards: s.archivedCards,
            totalRunning: s.totalRunning,
            totalNeedsYou: s.totalNeedsYou,
            machines: s.machines.map { m in
                NativeShellMachineCountRecord(
                    machineID: m.machineId,
                    totalCards: m.totalCards,
                    archivedCards: m.archivedCards,
                    runningCards: m.runningCards,
                    needsYouCards: m.needsYouCards,
                    latestUpdatedAtMs: m.latestUpdatedAtMs > 0 ? m.latestUpdatedAtMs : nil,
                    rootCards: m.rootCards
                )
            },
            totalRoots: s.totalRoots
        )
    }

    static func mapShellCardRecordV3(_ card: FfiShellCardRecord) -> NativeShellCardRecord {
        let blob = String(data: card.payload, encoding: .utf8).flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        let project = resolveProjectName(blob: blob, fallbackProjectID: card.projectId)
        let isPinned = (blob?["pinned"] as? Bool) ?? (blob?["isPinned"] as? Bool)
            ?? ((blob?["pinnedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
        let subtitle = (blob?["latestAnswerExcerpt"] as? String) ?? (blob?["subtitle"] as? String) ?? ""
        let owned = (blob?["owned"] as? Bool) ?? false
        let unread = (blob?["unreadCount"] as? Int) ?? ((blob?["unread"] as? Bool) == true ? 1 : 0)
        let lineage = LiveGoatCoreClientProjections.extractShellCardLineage(from: blob, cardKind: (blob?["kind"] as? String) ?? "thread")
        return NativeShellCardRecord(
            environmentID: card.machineId,
            threadID: card.threadId,
            title: card.title,
            projectName: project,
            previewText: subtitle,
            status: card.status,
            running: card.running,
            needsYou: card.needsYou,
            archived: card.archived,
            pinned: isPinned,
            ownedAgent: owned,
            unreadCount: unread,
            updatedAtMs: card.updatedAtMs,
            botSession: lineage.botSession,
            botWorkKind: lineage.botWorkKind,
            launchedBy: lineage.launchedBy,
            launchedByVia: lineage.launchedByVia,
            launchedByEnvironmentID: lineage.launchedByEnvironmentID,
            lineageParentThreadID: lineage.lineageParentThreadID ?? card.parentThreadId,
            lineageRelationship: lineage.lineageRelationship,
            sideChatOfThreadID: lineage.sideChatOfThreadID
        )
    }

    static func mapShellCard(_ card: FfiShellCard) -> NativeShellCardRecord {
        let lowerStatus = card.status.lowercased()
        let blob = LiveGoatCoreClientProjections.parseJSONObject(card.jsonBlob)
        let isPinned = (blob?["pinned"] as? Bool) ?? (blob?["isPinned"] as? Bool)
            ?? ((blob?["pinnedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
        let isArchived = (blob?["archived"] as? Bool) ?? (blob?["isArchived"] as? Bool)
            ?? (((blob?["archivedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false) || lowerStatus == "archived")
        let lineage = LiveGoatCoreClientProjections.extractShellCardLineage(from: blob, cardKind: card.kind)
        return NativeShellCardRecord(
            environmentID: card.environmentId,
            threadID: card.threadId,
            title: card.title,
            projectName: resolveProjectName(blob: blob, fallbackProjectID: card.projectId),
            previewText: card.subtitle,
            status: card.status,
            running: lowerStatus == "running",
            needsYou: (blob?["needsYou"] as? [String: Any]) != nil || lowerStatus == "needs_approval" || lowerStatus == "needs_you",
            archived: isArchived,
            pinned: isPinned,
            ownedAgent: card.owned,
            unreadCount: Int(card.unreadCount),
            updatedAtMs: card.sortTsMs,
            botSession: lineage.botSession,
            botWorkKind: lineage.botWorkKind,
            launchedBy: lineage.launchedBy,
            launchedByVia: lineage.launchedByVia,
            launchedByEnvironmentID: lineage.launchedByEnvironmentID,
            lineageParentThreadID: lineage.lineageParentThreadID,
            lineageRelationship: lineage.lineageRelationship,
            sideChatOfThreadID: lineage.sideChatOfThreadID
        )
    }

    private static func resolveProjectName(blob: [String: Any]?, fallbackProjectID: String) -> String {
        if let raw = blob?["projectName"] as? String, !raw.isEmpty, !LiveGoatCoreClientFrames.looksLikeUUID(raw) {
            return ThreadProjectLabel.stripManagedBareRepoSuffix(raw)
        }
        if let cwd = (blob?["effectiveCwd"] as? String) ?? (blob?["cwd"] as? String),
           !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return ThreadProjectLabel.folderLabel(cwd, nil) ?? URL(fileURLWithPath: cwd).lastPathComponent
        }
        if !fallbackProjectID.isEmpty, !LiveGoatCoreClientFrames.looksLikeUUID(fallbackProjectID) {
            return ThreadProjectLabel.stripManagedBareRepoSuffix(fallbackProjectID)
        }
        return ""
    }

    static func mapActivityItem(_ item: FfiActivityItem) -> NativeActivityItemRecord {
        let bucket: String = switch item.bucket {
        case .needsYou: "needs_you"
        case .running: "running"
        case .unreadDone: "unread_done"
        case .snoozed: "snoozed"
        case .settled: "settled"
        }
        let reason: String? = item.needsYouReasons.first.map {
            switch $0 {
            case .pendingApproval, .pendingSubagentRequest, .actionableProposedPlan: "approval"
            case .pendingUserInput, .pendingGuestMessage: "question"
            case .runFailed, .runtimeError: "run_failed"
            }
        }
        return NativeActivityItemRecord(
            id: item.key.itemId, environmentID: item.key.environmentId, threadID: item.key.itemId,
            title: item.title, summary: reason ?? item.title, bucket: bucket, reason: reason,
            unread: item.isUnread, snoozedUntilMs: item.snooze.map { Int64($0.snoozedUntilMs) },
            updatedAtMs: Int64(item.lastActivityAtMs)
        )
    }

    static func extractMarkdownText(from snapshot: FfiMarkdownSnapshot) -> String? {
        var chunks: [String] = []
        for block in snapshot.committedBlocks + snapshot.tailBlocks {
            for node in block.nodes {
                switch node.kind {
                case .paragraph(let rich), .heading(_, _, let rich):
                    if !rich.text.isEmpty { chunks.append(rich.text) }
                case .codeBlock(_, _, _, let lang, let code) where !code.isEmpty:
                    chunks.append("```\(lang ?? "")\n\(code)\n```")
                default: break
                }
            }
        }
        let joined = chunks.joined(separator: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return joined.isEmpty ? nil : joined
    }

    static func mapOutboxEntry(_ entry: FfiOutboxEntry) -> NativeOutboxEntryRecord {
        NativeOutboxEntryRecord(
            entryID: entry.entryId, clientRequestID: entry.clientRequestId, environmentID: entry.environmentId,
            scopeID: entry.scopeId, kind: entry.kind == .offlineApproval ? .offlineApproval : .threadMessage,
            payloadJSON: entry.payloadJson, status: outboxStatusLabel(entry.status),
            lastError: entry.lastError, createdAtMs: entry.createdAtMs, attachmentPathCount: entry.attachmentPaths.count
        )
    }

    static func outboxStatusLabel(_ status: FfiOutboxEntryStatus) -> String {
        switch status {
        case .queued, .retryScheduled: "queued"
        case .inFlight: "sending"
        case .failedPermanent: "failed"
        case .delivered: "delivered"
        }
    }
}
#else
extension UniFFINativeClientBridge {
    public func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { throw GoatCoreError.coreBindingNotAttached(operation: "subscribeWake") }
    public func unsubscribeWake(token: UInt64) {}
    public func drainChanges(maxItems: UInt32) -> NativeChangeBatch { NativeChangeBatch(changes: [], hasMore: false) }
    public func setActiveSurface(_ surface: NativeClientSurface) {}
    public func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { FfiBoundaryMetricsSnapshot() }
    public func canonicalMethodName(_ method: String) -> String { method }
    public func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { throw GoatCoreError.coreBindingNotAttached(operation: "openManagedSocket") }
    public func closeManagedSocket(socketID: String, reason: String) {}
    public func sendRawText(socketID: String, text: String) throws { throw GoatCoreError.coreBindingNotAttached(operation: "sendRawText") }
    public func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendRpcRequest(\(method))")
    }
    public func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeTopic(\(topic))")
    }
    public func newPhoneIdentity() throws -> PenPhoneIdentityRecord { throw GoatCoreError.coreBindingNotAttached(operation: "newPhoneIdentity") }
    public func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { throw GoatCoreError.coreBindingNotAttached(operation: "phoneIdentity") }
    public func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { throw GoatCoreError.coreBindingNotAttached(operation: "pairOpen") }
    public func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse { throw GoatCoreError.coreBindingNotAttached(operation: "pairHttp") }
    public func pairClose(handleID: String) {}
    public func shellSummary() -> NativeShellSummaryRecord? { nil }
    public func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { throw GoatCoreError.coreBindingNotAttached(operation: "queryShellCards") }
    public func queryShellCardsPage(environmentID: String?, rootOnly: Bool, limit: UInt32) throws -> NativeShellCardPageResult { throw GoatCoreError.coreBindingNotAttached(operation: "queryShellCardsPage") }
    public func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { throw GoatCoreError.coreBindingNotAttached(operation: "listActivityItems") }
    public func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { nil }
    public func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "enqueueOutbox")
    }
    public func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { throw GoatCoreError.coreBindingNotAttached(operation: "listOutbox") }
    public func ackOutboxDelivered(clientRequestID: String) throws { throw GoatCoreError.coreBindingNotAttached(operation: "ackOutboxDelivered") }
    public func cancelOutbox(entryID: String) throws -> Bool { throw GoatCoreError.coreBindingNotAttached(operation: "cancelOutbox") }
    public func retryOutbox(entryID: String) throws -> Bool { throw GoatCoreError.coreBindingNotAttached(operation: "retryOutbox") }
    public func pauseWrites() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 0, openConnections: 0) }
    public func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { throw GoatCoreError.coreBindingNotAttached(operation: "quiesceAndClose") }
    public func willEnterForeground() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 0, openConnections: 0) }
    public func didBecomeActive() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 0, openConnections: 0) }
    public func trimMemory() -> NativeTrimReport { NativeTrimReport(freedBytes: 0) }
}
#endif
