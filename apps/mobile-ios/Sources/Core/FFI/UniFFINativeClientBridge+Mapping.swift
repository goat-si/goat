import Foundation

/// Read-only wrapper around a single pre-parsed JSON object dictionary passed across Sendable boundaries
/// so inbound WebSocket frames are parsed ONCE outside `UniFFINativeClientBridge.lock` instead of 3-5×.
struct PreParsedJSONObject: @unchecked Sendable {
    let dict: [String: Any]
}

extension UniFFINativeClientBridge {
    /// Structured error detail extracted from a failed `command_result` or request-correlated
    /// `error` frame before Rust FFI collapses it to a numeric code.
    struct ExtractedRpcErrorDetail: Equatable, Sendable {
        let requestID: String
        let reason: String?
        let message: String?
    }

    /// Extracts the host's structured `error.reason` (or `code`) and user-facing `error.message`
    /// from an already-parsed frame root with zero extra JSON parses.
    static func extractRpcErrorDetail(from root: [String: Any]) -> ExtractedRpcErrorDetail? {
        guard let frameType = root["type"] as? String,
              let reqID = (root["reqId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !reqID.isEmpty,
              !UniFFINativeClientBridge.isTransportNegotiationFrame(frameType: frameType, reqID: reqID) else {
            return nil
        }
        if frameType == "command_result" {
            guard (root["ok"] as? Bool) == false,
                  let errObj = root["error"] as? [String: Any] else {
                return nil
            }
            let reason = Self.nonEmptyTrimmed(errObj["reason"] as? String)
                ?? Self.nonEmptyTrimmed(errObj["code"] as? String)
            let msg = Self.nonEmptyTrimmed(errObj["message"] as? String)
            guard reason != nil || msg != nil else { return nil }
            return ExtractedRpcErrorDetail(requestID: reqID, reason: reason, message: msg)
        }
        if frameType == "error" {
            let code = Self.nonEmptyTrimmed(root["code"] as? String)
            let msg = Self.nonEmptyTrimmed(root["message"] as? String)
            guard code != nil || msg != nil else { return nil }
            return ExtractedRpcErrorDetail(requestID: reqID, reason: code, message: msg)
        }
        return nil
    }

    /// Extracts the host's structured `error.reason` (or `code`) and user-facing `error.message`
    /// from a failed `command_result` or request-correlated `error` frame synchronously before
    /// `ingestRawFrame` wakes the async drain queue.
    static func extractRpcErrorDetail(from rawJSON: String) -> ExtractedRpcErrorDetail? {
        guard rawJSON.contains("\"command_result\"") || rawJSON.contains("\"error\"") else {
            return nil
        }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            return nil
        }
        return extractRpcErrorDetail(from: root)
    }

    private static func nonEmptyTrimmed(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }

    /// Extracts the host's user-facing `error.message` from a failed `command_result` or
    /// request-correlated `error` frame before Rust FFI collapses it to a numeric code.
    static func extractRpcErrorMessage(from rawJSON: String) -> (requestID: String, message: String)? {
        guard let detail = extractRpcErrorDetail(from: rawJSON),
              let msg = detail.message else {
            return nil
        }
        return (detail.requestID, msg)
    }

    static func resolveRpcErrorMessage(
        ok: Bool,
        resultJSON: String?,
        cachedMessage: String?,
        errorCode: String?
    ) -> String? {
        guard !ok else { return nil }
        if let cached = cachedMessage?.trimmingCharacters(in: .whitespacesAndNewlines), !cached.isEmpty {
            return cached
        }
        if let resultJSON = resultJSON?.trimmingCharacters(in: .whitespacesAndNewlines), !resultJSON.isEmpty {
            return resultJSON
        }
        return errorCode.map { "RPC error \($0)" } ?? "RPC request failed"
    }

    /// Formats a WebSocket close code into the canonical `NativeClientChange.socketStateChanged` detail token.
    static func formatCloseCodeDetail(_ closeCode: UInt16?) -> String? {
        closeCode.map { "closeCode=\($0)" }
    }

    /// Parses a WebSocket close code from `NativeClientChange.socketStateChanged.detail` (handling both
    /// canonical `"closeCode=1006"` / `"closeCode=4401 reason=..."` and bare `"1006"` forms without
    /// substring false positives such as `"14401"` matching `4401`).
    static func parseSocketCloseCode(from detail: String?) -> UInt16? {
        guard let raw = detail?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        if let direct = UInt16(raw) {
            return direct
        }
        let tokens = raw.split(whereSeparator: { $0.isWhitespace || $0 == "," || $0 == ";" })
        for token in tokens {
            let lower = token.lowercased()
            let valueSlice: Substring?
            if lower.hasPrefix("closecode=") {
                valueSlice = token.dropFirst("closecode=".count)
            } else if lower.hasPrefix("code=") {
                valueSlice = token.dropFirst("code=".count)
            } else {
                valueSlice = nil
            }
            if let valueSlice {
                let digits = valueSlice.prefix(while: { $0.isASCII && $0.isNumber })
                if !digits.isEmpty, let parsed = UInt16(digits) {
                    return parsed
                }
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
    ) -> (
        changes: [NativeClientChange],
        rpcResponseCount: UInt64,
        socketUpdates: [(environmentID: String, socketID: String, epoch: UInt64?)]
    ) {
        var mapped: [NativeClientChange] = []
        var rpcResponses: UInt64 = 0
        var socketUpdates: [(environmentID: String, socketID: String, epoch: UInt64?)] = []
        mapped.reserveCapacity(batch.changes.count)

        for item in batch.changes {
            switch item {
            case .workspaceInvalidated(_, let revision):
                mapped.append(.workspaceSnapshotChanged(revision: revision))
            case .visibleThreadDelta(let envID, let threadID, let itemID, let offsetUtf16, let text, let isFinal, let revision, let streamKind, let replace, _):
                if let streamKind, !UniFFINativeClientBridge.isAssistantTextStreamKind(streamKind) {
                    continue
                }
                if !itemID.isEmpty, isNonAssistantStreamItem?(envID, threadID, itemID) == true {
                    continue
                }
                mapped.append(.threadDeltaAvailable(
                    environmentID: envID,
                    threadID: threadID,
                    revision: revision,
                    itemID: itemID,
                    offsetUTF16: replace ? 0 : offsetUtf16,
                    text: text,
                    isFinal: isFinal
                ))
            case .inboxSummaryUpdated(let needsYou, _, _, _, _):
                mapped.append(.inboxSummaryUpdated(needsYouCount: needsYou))
            case .outboxDelivered(let clientRequestID, _):
                mapped.append(.outboxChanged(environmentID: "", scopeID: clientRequestID))
            case .rpcResponseReceived(let envID, let reqID, _, let ok, let resultJSON, let errorCode, let errorMessage, _):
                rpcResponses &+= 1
                let cached = ok ? nil : consumeRpcErrorDetail?(reqID)
                let resolvedCode = cached?.reason ?? errorCode
                let errMsg = Self.resolveRpcErrorMessage(
                    ok: ok,
                    resultJSON: resultJSON,
                    cachedMessage: cached?.message ?? errorMessage,
                    errorCode: resolvedCode
                )
                mapped.append(.rpcResponseReceived(
                    environmentID: envID,
                    requestID: reqID,
                    ok: ok,
                    resultJSON: resultJSON,
                    errorCode: resolvedCode,
                    errorMessage: errMsg
                ))
            case .socketStateChanged(let envID, let socketID, let connected, let epoch, let closeCode, _):
                socketUpdates.append((environmentID: envID, socketID: socketID, epoch: connected ? epoch : nil))
                let state = connected ? "connected" : "disconnected"
                let detail = Self.formatCloseCodeDetail(closeCode)
                mapped.append(.socketStateChanged(environmentID: envID, socketID: socketID, state: state, detail: detail))
            case .rpcProgressReceived, .resyncRequested:
                mapped.append(.unknown(kind: "progress"))
            }
        }
        return (mapped, rpcResponses, socketUpdates)
    }

    static func mapShellCard(_ card: FfiShellCard) -> NativeShellCardRecord {
        let lowerStatus = card.status.lowercased()
        let blob = LiveGoatCoreClientProjections.parseJSONObject(card.jsonBlob)
        let hasPinnedAt = ((blob?["pinnedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
        let hasArchivedAt = ((blob?["archivedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
        let isPinned = (blob?["pinned"] as? Bool) ?? (blob?["isPinned"] as? Bool) ?? hasPinnedAt
        let isArchived = (blob?["archived"] as? Bool) ?? (blob?["isArchived"] as? Bool) ?? (hasArchivedAt || lowerStatus == "archived")
        let explicitNeedsYou = (blob?["needsYou"] as? [String: Any]) != nil
        let rawProject = (blob?["projectName"] as? String) ?? ""
        let resolvedProject: String
        if !rawProject.isEmpty, !LiveGoatCoreClientFrames.looksLikeUUID(rawProject) {
            resolvedProject = ThreadProjectLabel.stripManagedBareRepoSuffix(rawProject)
        } else if let cwd = (blob?["effectiveCwd"] as? String) ?? (blob?["cwd"] as? String),
                  !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            resolvedProject = ThreadProjectLabel.folderLabel(cwd, nil) ?? URL(fileURLWithPath: cwd).lastPathComponent
        } else if !card.projectId.isEmpty, !LiveGoatCoreClientFrames.looksLikeUUID(card.projectId) {
            resolvedProject = ThreadProjectLabel.stripManagedBareRepoSuffix(card.projectId)
        } else {
            resolvedProject = ""
        }
        let lineage = LiveGoatCoreClientProjections.extractShellCardLineage(from: blob, cardKind: card.kind)
        return NativeShellCardRecord(
            environmentID: card.environmentId,
            threadID: card.threadId,
            title: card.title,
            projectName: resolvedProject,
            previewText: card.subtitle,
            status: card.status,
            running: lowerStatus == "running",
            needsYou: explicitNeedsYou || lowerStatus == "needs_approval" || lowerStatus == "needs_you",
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

    static func mapActivityItem(_ item: FfiActivityItem) -> NativeActivityItemRecord {
        let bucket: String
        switch item.bucket {
        case .needsYou: bucket = "needs_you"
        case .running: bucket = "running"
        case .unreadDone: bucket = "unread_done"
        case .snoozed: bucket = "snoozed"
        case .settled: bucket = "settled"
        }
        let reason = item.needsYouReasons.first.map(reasonLabel)
        let snoozeUntil = item.snooze.map { Int64($0.snoozedUntilMs) }
        return NativeActivityItemRecord(
            id: item.key.itemId,
            environmentID: item.key.environmentId,
            threadID: item.key.itemId,
            title: item.title,
            summary: reason ?? item.title,
            bucket: bucket,
            reason: reason,
            unread: item.isUnread,
            snoozedUntilMs: snoozeUntil,
            updatedAtMs: Int64(item.lastActivityAtMs)
        )
    }

    static func extractMarkdownText(from snapshot: FfiMarkdownSnapshot) -> String? {
        let blocks = snapshot.committedBlocks + snapshot.tailBlocks
        var chunks: [String] = []
        for block in blocks {
            for node in block.nodes {
                switch node.kind {
                case .paragraph(let rich):
                    if !rich.text.isEmpty { chunks.append(rich.text) }
                case .heading(_, _, let rich):
                    if !rich.text.isEmpty { chunks.append(rich.text) }
                case .codeBlock(_, _, _, let lang, let code):
                    if !code.isEmpty {
                        chunks.append("```\(lang ?? "")\n\(code)\n```")
                    }
                case .blockQuote, .listBlock, .listItem, .table, .thematicBreak:
                    break
                }
            }
        }
        let joined = chunks.joined(separator: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return joined.isEmpty ? nil : joined
    }

    static func mapOutboxEntry(_ entry: FfiOutboxEntry) -> NativeOutboxEntryRecord {
        let kind: NativeOutboxKind = entry.kind == .offlineApproval ? .offlineApproval : .threadMessage
        return NativeOutboxEntryRecord(
            entryID: entry.entryId,
            clientRequestID: entry.clientRequestId,
            environmentID: entry.environmentId,
            scopeID: entry.scopeId,
            kind: kind,
            payloadJSON: entry.payloadJson,
            status: outboxStatusLabel(entry.status),
            lastError: entry.lastError,
            createdAtMs: entry.createdAtMs,
            attachmentPathCount: entry.attachmentPaths.count
        )
    }

    static func outboxStatusLabel(_ status: FfiOutboxEntryStatus) -> String {
        switch status {
        case .queued, .retryScheduled: return "queued"
        case .inFlight: return "sending"
        case .failedPermanent: return "failed"
        case .delivered: return "delivered"
        }
    }

    private static func reasonLabel(_ reason: FfiNeedsYouReason) -> String {
        switch reason {
        case .pendingApproval, .pendingSubagentRequest, .actionableProposedPlan: return "approval"
        case .pendingUserInput, .pendingGuestMessage: return "question"
        case .runFailed, .runtimeError: return "run_failed"
        }
    }
}
#endif

#if !canImport(GoatClientCore)
extension UniFFINativeClientBridge {
    public func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeWake")
    }
    public func unsubscribeWake(token: UInt64) {}
    public func drainChanges(maxItems: UInt32) -> NativeChangeBatch { NativeChangeBatch(changes: [], hasMore: false) }
    public func setActiveSurface(_ surface: NativeClientSurface) {}
    public func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { FfiBoundaryMetricsSnapshot() }
    public func canonicalMethodName(_ method: String) -> String { method }
    public func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "openManagedSocket")
    }
    public func closeManagedSocket(socketID: String, reason: String) {}
    public func sendRawText(socketID: String, text: String) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendRawText")
    }
    public func sendRpcRequest(
        socketID: String,
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64?
    ) throws -> String {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendRpcRequest(\(method))")
    }
    public func subscribeTopic(
        socketID: String,
        environmentID: String,
        topic: String,
        paramsJSON: String?,
        cursor: String?
    ) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeTopic(\(topic))")
    }
    public func newPhoneIdentity() throws -> PenPhoneIdentityRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "newPhoneIdentity")
    }
    public func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "phoneIdentity")
    }
    public func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "pairOpen")
    }
    public func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "pairHttp")
    }
    public func pairClose(handleID: String) {}
    public func shellSummary() -> NativeShellSummaryRecord? { nil }
    public func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "queryShellCards")
    }
    public func queryShellCardsPage(environmentID: String?, rootOnly: Bool, limit: UInt32) throws -> NativeShellCardPageResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "queryShellCardsPage")
    }
    public func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "listActivityItems")
    }
    public func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { nil }
    public func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
        kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "enqueueOutbox")
    }
    public func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "listOutbox")
    }
    public func ackOutboxDelivered(clientRequestID: String) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "ackOutboxDelivered")
    }
    public func cancelOutbox(entryID: String) throws -> Bool {
        throw GoatCoreError.coreBindingNotAttached(operation: "cancelOutbox")
    }
    public func retryOutbox(entryID: String) throws -> Bool {
        throw GoatCoreError.coreBindingNotAttached(operation: "retryOutbox")
    }
    public func pauseWrites() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 0, openConnections: 0) }
    public func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        throw GoatCoreError.coreBindingNotAttached(operation: "quiesceAndClose")
    }
    public func willEnterForeground() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 0, openConnections: 0) }
    public func didBecomeActive() -> NativeLifecycleReport { NativeLifecycleReport(lifecycleGeneration: 0, openConnections: 0) }
    public func trimMemory() -> NativeTrimReport { NativeTrimReport(freedBytes: 0) }
}
#endif
