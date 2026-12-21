import Foundation

extension GoatBotPageProjection {
    static let placeholderReplies: Set<String> = [
        "no_reply",
        "no response",
        "no response.",
        "(no response)",
        "[silent]",
    ]

    /// Rust `InputSource::is_human()` (`crates/goat2-contracts/src/log/input_events.rs:84-94`).
    static let humanSourceKinds: Set<String> = [
        "", "user", "slack", "discord", "telegram", "sidecar",
    ]
    static let sentenceEndCharacters: Set<Character> = [
        ".", "!", "?", "…", "。", "！", "？",
    ]

    struct UserNotifiedEntry {
        let seq: UInt64
        let runID: String?
        let kind: String
        let source: String?
        let text: String
        let createdAt: Date
    }

    struct RunWatermarks {
        var inputs: [String] = []
        var answered: Set<String> = []
        var results: Set<String> = []
    }

    static func selectUserNotifiedIndices(
        entries: [(index: Int, entry: UserNotifiedEntry)],
        completedAssistantTextsByRun: [String: [String]],
        activeRunID: String?,
        activeStreamingTexts: [String]
    ) -> Set<Int> {
        guard !entries.isEmpty else { return [] }
        var remainingByRun = completedAssistantTextsByRun
        var remainingStreaming = activeStreamingTexts
        var selected: Set<Int> = []
        for pair in entries {
            let entry = pair.entry
            if entry.kind == "result", isPlaceholder(entry.text) { continue }
            if let rid = entry.runID, entry.source == "session" {
                if var completed = remainingByRun[rid], !completed.isEmpty {
                    let allowSuffix = entry.kind == "result"
                    if let idx = completed.firstIndex(where: { allowSuffix ? isFinalTextMirror(assistantText: $0, notifiedText: entry.text) : $0 == entry.text }) {
                        completed.remove(at: idx)
                        remainingByRun[rid] = completed
                        continue
                    }
                }
                if rid == activeRunID, let sIdx = remainingStreaming.firstIndex(of: entry.text) {
                    remainingStreaming.remove(at: sIdx)
                    continue
                }
            }
            selected.insert(pair.index)
        }
        return selected
    }

    static func isFinalTextMirror(assistantText: String, notifiedText: String) -> Bool {
        if assistantText == notifiedText { return true }
        guard assistantText.count > notifiedText.count, assistantText.hasSuffix(notifiedText) else { return false }
        let prefixRaw = assistantText[..<assistantText.index(assistantText.endIndex, offsetBy: -notifiedText.count)]
        guard let lastChar = prefixRaw.last, lastChar.isWhitespace else { return false }
        guard let endChar = prefixRaw.trimmingCharacters(in: .whitespacesAndNewlines).last else { return false }
        return sentenceEndCharacters.contains(endChar)
    }

    static func isPersonInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").lowercased()
        if createdBy == "agent" || createdBy == "system" || createdBy == "t3code" || createdBy == "automation" {
            return false
        }
        if ((entry["creationSource"] as? String) ?? "").lowercased() == "mcp" { return false }
        for key in ["from", "source"] {
            if let dict = entry[key] as? [String: Any] {
                let kind = ((dict["kind"] as? String) ?? "").lowercased()
                if !humanSourceKinds.contains(kind) { return false }
            } else if let raw = entry[key] as? String {
                let kind = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if !humanSourceKinds.contains(kind) { return false }
            }
        }
        return nonEmpty(entry["senderThreadId"]) == nil
    }

    static func isBotInternalNoticeText(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.hasPrefix("[GOAT:") || t.hasPrefix("[GOAT watchdog:") || t.hasPrefix("[GOAT work ledger:")
            || t.hasPrefix("[GOAT work queue]") || t.hasPrefix("[GOAT runtime note:")
            || t.hasPrefix("<remote_reports>") || t.hasPrefix("<remote_reports ")
            || t.hasPrefix("<goat_skill") || t.hasPrefix("Decision answered:")
            || t.hasPrefix("Decision expired:") || t.hasPrefix("Decision withdrawn:")
            || ThreadBoardWakeParser.isBoardWakeText(t) {
            return true
        }
        return ThreadPrWatchParser.parse(t) != nil
    }

    struct PreparedPage {
        let entries: [[String: Any]]
        let dates: [Date]
        let hasMoreHistory: Bool
        let oldestSeq: UInt64?
        let fallbackNow: Date
    }

    static func preparePage(pageJSON: String?) -> PreparedPage {
        let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let unsorted = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []
        let sorted: [[String: Any]] = unsorted.enumerated().sorted { lhs, rhs in
            let lSeq = LiveGoatCoreClientProjections.uint64Value(lhs.element["seq"])
            let rSeq = LiveGoatCoreClientProjections.uint64Value(rhs.element["seq"])
            if let lSeq, let rSeq, lSeq != rSeq { return lSeq < rSeq }
            return lhs.offset < rhs.offset
        }.map(\.element)
        let hasMore = (pageObj?["hasMore"] as? Bool) ?? (root?["hasMore"] as? Bool) ?? false
        let oldest = LiveGoatCoreClientProjections.uint64Value(pageObj?["nextBefore"])
            ?? LiveGoatCoreClientProjections.uint64Value(root?["nextBefore"])
            ?? sorted.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
        let now = Date()
        var dates: [Date] = []
        dates.reserveCapacity(sorted.count)
        var running = now
        for entry in sorted {
            let (c, u) = LiveGoatCoreClientProjections.parseDates(entry)
            if let d = c ?? u { running = d }
            dates.append(running)
        }
        return PreparedPage(entries: sorted, dates: dates, hasMoreHistory: hasMore, oldestSeq: oldest, fallbackNow: now)
    }

    static func decodeInlineProposal(_ container: [String: Any], allowSelf: Bool) -> GoatBotProposal? {
        guard let proposalObj = (container["botProposal"] as? [String: Any])
            ?? (container["proposal"] as? [String: Any])
            ?? (allowSelf ? container : nil) else {
            return nil
        }
        return GoatBotProposalProjection.parse(proposalObj)
    }

    static func decodeArtifactRef(_ entry: [String: Any], defaultMachineID: String?) -> GoatBotArtifactRef? {
        let obj = (entry["artifact"] as? [String: Any]) ?? entry
        guard let artifactID = nonEmpty(obj["artifactId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let title = nonEmpty(obj["title"]) ?? nonEmpty(obj["name"]) ?? artifactID
        let version: Int? = (obj["version"] as? Int) ?? (obj["version"] as? NSNumber)?.intValue
        let machineID = nonEmpty(obj["environmentId"]) ?? nonEmpty(obj["machineId"]) ?? defaultMachineID
        let machineLabel = nonEmpty(obj["machineLabel"]) ?? nonEmpty(obj["environmentLabel"]) ?? machineID ?? ""
        return GoatBotArtifactRef(artifactID: artifactID, title: title, version: version, machineLabel: machineLabel, machineID: machineID)
    }

    static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        guard !attachments.isEmpty else { return "" }
        let names = attachments.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !names.isEmpty { return names.joined(separator: ", ") }
        return attachments.count == 1 ? "1 attachment" : "\(attachments.count) attachments"
    }

    static func isPlaceholder(_ text: String) -> Bool {
        placeholderReplies.contains(text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    static func parseOpenApproval(
        _ obj: [String: Any],
        isCheckpoint: Bool,
        canOperate: Bool
    ) -> GoatBotApproval? {
        let kind = ((obj["kind"] as? String) ?? "").lowercased()
        if isCheckpoint {
            guard kind != "question" && kind != "decision" && kind != "usage_limit" else { return nil }
        } else {
            guard kind == "approval" || kind == "signin" else { return nil }
        }
        guard let reqID = nonEmpty(obj["requestId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let itemObj = obj["item"] as? [String: Any]
        let approvalObj = obj["approval"] as? [String: Any]
        let rawKind = (
            (itemObj?["requestKind"] as? String)
                ?? (approvalObj?["kind"] as? String)
                ?? (obj["requestKind"] as? String)
                ?? kind
        ).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if rawKind == "codex-hooks" || rawKind == "codex_hooks" { return nil }
        let requestKind: GoatBotApprovalRequestKind = switch rawKind {
        case "file", "file-change", "file_change", "edit": .fileChange
        case "read", "file-read", "file_read": .fileRead
        case "mcp-elicitation", "mcp_elicitation": .mcpElicitation
        case "permission": .permission
        default: .command
        }
        let detail = nonEmpty(itemObj?["prompt"])
            ?? nonEmpty(approvalObj?["command"])
            ?? nonEmpty(approvalObj?["prompt"])
            ?? nonEmpty(obj["context"])
            ?? nonEmpty(obj["summary"])
            ?? nonEmpty(obj["text"])
        let reason = nonEmpty(itemObj?["reason"]) ?? nonEmpty(approvalObj?["reason"]) ?? nonEmpty(obj["reason"])
        let title = nonEmpty(obj["summary"])
            ?? nonEmpty(obj["title"])
            ?? nonEmpty(itemObj?["title"])
            ?? nonEmpty(approvalObj?["title"])
            ?? "Approval required"
        return GoatBotApproval(
            requestID: reqID, threadTitle: title, requestKind: requestKind,
            detail: detail, reason: reason, canOperate: canOperate
        )
    }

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
}
