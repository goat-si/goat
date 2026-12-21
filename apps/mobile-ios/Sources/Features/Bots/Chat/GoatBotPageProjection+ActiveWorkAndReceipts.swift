import Foundation

/// Active-work lifecycle tracking and read-receipt/protocol sanitization extracted from
/// `GoatBotPageProjection+Helpers.swift` so every Chat source stays under the 600-line design-gate cap.
extension GoatBotPageProjection {
    static func updateActiveWork(
        id: String,
        title: String?,
        threadID: String?,
        machineID: String?,
        defaultMachineID: String?,
        status: String,
        byID: inout [String: GoatBotActiveWorkItem],
        order: inout [String]
    ) {
        let normalizedStatus = status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isTerminal = [
            "completed", "done", "succeeded", "failed", "error",
            "cancelled", "canceled", "stopped", "idle", "ready", "closed",
        ].contains(normalizedStatus)
        if isTerminal {
            byID.removeValue(forKey: id)
            return
        }
        guard ["running", "working", "in_progress", "active"].contains(normalizedStatus) else { return }
        let resolvedTitle = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let existing = byID[id]
        let finalTitle = resolvedTitle.isEmpty ? (existing?.title ?? "") : resolvedTitle
        let finalThreadID = threadID ?? existing?.threadID
        let finalMachineID = machineID ?? existing?.machineID ?? defaultMachineID
        if byID[id] == nil { order.append(id) }
        byID[id] = GoatBotActiveWorkItem(id: id, title: finalTitle, threadID: finalThreadID, machineID: finalMachineID)
    }

    static func recordCheckpointActiveTasks(
        _ tasks: [[String: Any]]?,
        defaultMachineID: String?,
        byID: inout [String: GoatBotActiveWorkItem],
        order: inout [String]
    ) {
        for taskObj in tasks ?? [] {
            guard let tid = nonEmpty(taskObj["taskId"]) ?? nonEmpty(taskObj["id"]) else { continue }
            let workerObj = taskObj["worker"] as? [String: Any]
            let wThread = nonEmpty(taskObj["workerThreadId"]) ?? nonEmpty(workerObj?["threadId"]) ?? nonEmpty(taskObj["threadId"])
            let wEnv = nonEmpty(taskObj["environmentId"]) ?? nonEmpty(workerObj?["environmentId"])
            let status = (taskObj["status"] as? String) ?? "running"
            updateActiveWork(
                id: tid, title: nonEmpty(taskObj["title"]), threadID: wThread, machineID: wEnv,
                defaultMachineID: defaultMachineID, status: status, byID: &byID, order: &order
            )
        }
    }

    static func recordTaskLifecycleEntry(
        tag: String,
        entry: [String: Any],
        defaultMachineID: String?,
        byID: inout [String: GoatBotActiveWorkItem],
        order: inout [String]
    ) {
        guard let tid = nonEmpty(entry["taskId"]) ?? nonEmpty(entry["id"]) else { return }
        let workerObj = entry["worker"] as? [String: Any]
        let wThread = nonEmpty(entry["workerThreadId"]) ?? nonEmpty(workerObj?["threadId"]) ?? nonEmpty(entry["threadId"])
        let wEnv = nonEmpty(entry["environmentId"]) ?? nonEmpty(workerObj?["environmentId"])
        let defaultStatus: String = switch tag {
        case "task.completed": "completed"
        case "task.failed": "failed"
        case "task.cancelled", "task.stopped": "cancelled"
        case "task.started", "task.progress": "running"
        default: ""
        }
        let status = nonEmpty(entry["status"]) ?? defaultStatus
        updateActiveWork(
            id: tid, title: nonEmpty(entry["title"]) ?? nonEmpty(entry["summary"]),
            threadID: wThread, machineID: wEnv, defaultMachineID: defaultMachineID,
            status: status, byID: &byID, order: &order
        )
    }

    static func correlateUserReadReceipts(
        rows: inout [GoatBotChatRow],
        rowRunIDByRowID: [String: String],
        unacceptedUserRowIDs: Set<String>
    ) {
        sanitizeBotRows(&rows)
        var botAtByRunID: [String: Date] = [:]
        var latestSubsequentNonProactiveBotAt: Date?
        for idx in rows.indices.reversed() {
            let row = rows[idx]
            if row.kind == .bot {
                if let rid = rowRunIDByRowID[row.id] {
                    botAtByRunID[rid] = row.createdAt
                }
                if !row.isProactive {
                    latestSubsequentNonProactiveBotAt = row.createdAt
                }
            } else if row.kind == .user, row.delivery == .sent, !unacceptedUserRowIDs.contains(row.id) {
                let correlatedAt: Date? = if let rid = rowRunIDByRowID[row.id] {
                    botAtByRunID[rid]
                } else {
                    latestSubsequentNonProactiveBotAt
                }
                if let correlatedAt {
                    rows[idx].delivery = .read(at: correlatedAt)
                }
            }
        }
    }

    /// Strips leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` / `<remote_reports>` protocol blocks from
    /// emitted `.bot` rows and removes any `.bot` row that becomes empty or suppressed (including streaming
    /// `NO_REPLY` / `[SILENT]` / fenced prefixes) BEFORE read-receipt correlation runs.
    private static func sanitizeBotRows(_ rows: inout [GoatBotChatRow]) {
        var cleaned: [GoatBotChatRow] = []
        cleaned.reserveCapacity(rows.count)
        for var row in rows {
            if row.kind == .bot {
                if row.isStreaming {
                    if isSuppressedStreamingBotText(row.text) { continue }
                } else {
                    if isPlaceholder(row.text) { continue }
                }
                let sanitized = sanitizeBotReplyText(row.text)
                if sanitized.isEmpty || (row.isStreaming ? isSuppressedStreamingBotText(sanitized) : isPlaceholder(sanitized)) {
                    continue
                }
                if sanitized != row.text { row.text = sanitized }
            }
            cleaned.append(row)
        }
        rows = cleaned
    }
}
