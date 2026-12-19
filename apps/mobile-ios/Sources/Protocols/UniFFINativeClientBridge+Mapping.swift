import Foundation
#if canImport(GoatClientCore)
import GoatClientCore

extension UniFFINativeClientBridge {
    static func mapChangeBatch(_ batch: FfiNativeChangeBatch) -> (
        changes: [NativeClientChange],
        rpcResponseCount: UInt64,
        socketUpdates: [(socketID: String, epoch: UInt64?)]
    ) {
        var mapped: [NativeClientChange] = []
        var rpcResponses: UInt64 = 0
        var socketUpdates: [(socketID: String, epoch: UInt64?)] = []
        mapped.reserveCapacity(batch.changes.count)

        for item in batch.changes {
            switch item {
            case .workspaceInvalidated(_, let revision):
                mapped.append(.workspaceSnapshotChanged(revision: revision))
            case .visibleThreadDelta(let envID, let threadID, _, _, _, _, let revision):
                mapped.append(.threadDeltaAvailable(environmentID: envID, threadID: threadID, revision: revision))
            case .inboxSummaryUpdated(let needsYou, _, _, _, _):
                mapped.append(.inboxSummaryUpdated(needsYouCount: needsYou))
            case .outboxDelivered(let clientRequestID, _):
                mapped.append(.outboxChanged(environmentID: "", scopeID: clientRequestID))
            case .rpcResponseReceived(let envID, let reqID, _, let ok, let resultJSON, let errorCode, _):
                rpcResponses &+= 1
                let codeString = errorCode.map { String($0) }
                let errMsg = ok ? nil : (resultJSON ?? codeString.map { "RPC error \($0)" } ?? "RPC request failed")
                mapped.append(.rpcResponseReceived(
                    environmentID: envID,
                    requestID: reqID,
                    ok: ok,
                    resultJSON: resultJSON,
                    errorCode: codeString,
                    errorMessage: errMsg
                ))
            case .socketStateChanged(let envID, let socketID, let connected, let epoch, let closeCode, _):
                socketUpdates.append((socketID: socketID, epoch: connected ? epoch : nil))
                let state = connected ? "connected" : "disconnected"
                let detail = closeCode.map { "closeCode=\($0)" }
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
        let isPinned = (blob?["pinned"] as? Bool) ?? (blob?["isPinned"] as? Bool) ?? false
        let isArchived = (blob?["archived"] as? Bool) ?? (blob?["isArchived"] as? Bool) ?? (lowerStatus == "archived")
        let explicitNeedsYou = (blob?["needsYou"] as? [String: Any]) != nil
        let rawProject = (blob?["projectName"] as? String) ?? ""
        let resolvedProject: String
        if !rawProject.isEmpty, !LiveGoatCoreClientFrames.looksLikeUUID(rawProject) {
            resolvedProject = rawProject
        } else if let cwd = (blob?["effectiveCwd"] as? String) ?? (blob?["cwd"] as? String),
                  !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            resolvedProject = URL(fileURLWithPath: cwd).lastPathComponent
        } else if !card.projectId.isEmpty, !LiveGoatCoreClientFrames.looksLikeUUID(card.projectId) {
            resolvedProject = card.projectId
        } else {
            resolvedProject = ""
        }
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
            updatedAtMs: card.sortTsMs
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
            createdAtMs: entry.createdAtMs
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
