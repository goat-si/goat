import Foundation

/// Dedicated GOAT Bot thread page (`HostFrame::Page` `lines: Vec<LogLine>`) projection matching RN
/// `packages/client-runtime/src/goat2/threadProjection.ts` and `threadProjectionUserNotified.ts`:
/// - `user.notified` (`ack` / `result` / `notice`) ALWAYS projects as `.bot` (NEVER `.user`!).
/// - Deduplicates `source == "session"` `user.notified` lines that mirror a completed or streaming
///   `assistant_message` of the same run (exact or stripped-ack `isFinalTextMirror`), and hides
///   post-result closing chatter (`"전송했습니다."`, `"Sent."`) once all person inputs of a run are answered.
/// - Suppresses `NO_REPLY` / `No response.` / `(no response)` placeholders and non-person system/agent wakes.
enum GoatBotPageProjection {
    private static let placeholderReplies: Set<String> = [
        "no_reply",
        "no response",
        "no response.",
        "(no response)",
        "[silent]",
    ]

    /// Rust `InputSource::is_human()` (`crates/goat2-contracts/src/log/input_events.rs:84-94`).
    private static let humanSourceKinds: Set<String> = [
        "", "user", "slack", "discord", "telegram", "sidecar",
    ]

    private static let sentenceEndCharacters: Set<Character> = [
        ".", "!", "?", "…", "。", "！", "？",
    ]

    private struct UserNotifiedEntry {
        let seq: UInt64
        let runID: String?
        let kind: String
        let source: String?
        let text: String
        let createdAt: Date
    }

    private struct RunWatermarks {
        var inputs: [String] = []
        var answered: Set<String> = []
        var results: Set<String> = []
    }

    static func project(
        pageJSON: String?,
        activeMarkdownOverride: String?,
        botID: String,
        chatID: String,
        canOperate: Bool
    ) -> GoatBotChatSnapshot {
        let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let rawEntries = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []

        let (coveredInputIDs, suppressedInputIDs) = LiveGoatCoreClientProjections.collectCoveredAndSuppressedInputIDs(from: rawEntries)

        // Pass 1: track run lifecycle, person vs non-person inputs, and result watermarks in log order.
        var nonPersonInputIDs: Set<String> = []
        var knownRunIDs: Set<String> = []
        var runWatermarks: [String: RunWatermarks] = [:]
        var finishedRunIDs: Set<String> = []
        var activeRunID: String?
        var sawRunLifecycle = false
        var hiddenCompletedIndices: Set<Int> = []

        func isRunAnswered(_ runID: String?) -> Bool {
            guard let runID, knownRunIDs.contains(runID), let wm = runWatermarks[runID] else { return false }
            return !wm.results.isEmpty && wm.inputs.allSatisfy { wm.answered.contains($0) }
        }

        func bindInput(_ inputID: String, to runID: String) {
            guard !nonPersonInputIDs.contains(inputID) else { return }
            var wm = runWatermarks[runID] ?? RunWatermarks()
            if !wm.inputs.contains(inputID) {
                wm.inputs.append(inputID)
            }
            runWatermarks[runID] = wm
        }

        for (index, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            switch tag {
            case "checkpoint":
                if let fold = entry["fold"] as? [String: Any] {
                    let queued = (fold["queuedInputs"] as? [[String: Any]]) ?? []
                    let steered = (fold["steeredInputs"] as? [[String: Any]]) ?? []
                    for q in queued + steered {
                        if let qid = nonEmpty(q["inputId"]) {
                            let sourceKind = ((q["source"] as? [String: Any])?["kind"] as? String ?? "").lowercased()
                            let createdBy = ((q["createdBy"] as? String) ?? "").lowercased()
                            let isPerson = humanSourceKinds.contains(sourceKind)
                                && createdBy != "agent" && createdBy != "system"
                                && createdBy != "t3code" && createdBy != "automation"
                            if !isPerson { nonPersonInputIDs.insert(qid) }
                        }
                    }
                    if let rid = nonEmpty(fold["activeRunId"]) {
                        knownRunIDs.insert(rid)
                        activeRunID = rid
                        if let activeIDs = fold["activeRunInputIds"] as? [String] {
                            for id in activeIDs { bindInput(id, to: rid) }
                        }
                        for q in steered {
                            if let qid = nonEmpty(q["inputId"]) { bindInput(qid, to: rid) }
                        }
                    }
                }

            case "input.accepted":
                let inputID = nonEmpty(entry["inputId"]) ?? nonEmpty(entry["id"]) ?? ""
                if !inputID.isEmpty, !isPersonInput(entry) {
                    nonPersonInputIDs.insert(inputID)
                }

            case "run.started":
                sawRunLifecycle = true
                if let rid = nonEmpty(entry["runId"]) {
                    activeRunID = rid
                    knownRunIDs.insert(rid)
                    if let inputIDs = entry["inputIds"] as? [String] {
                        for id in inputIDs {
                            bindInput(id, to: rid)
                        }
                    }
                }

            case "run.finished":
                sawRunLifecycle = true
                let rid = nonEmpty(entry["runId"])
                if let rid {
                    finishedRunIDs.insert(rid)
                    if activeRunID == rid { activeRunID = nil }
                } else {
                    activeRunID = nil
                }

            case "input.delivered":
                let rid = nonEmpty(entry["runId"]) ?? activeRunID
                let inputID = nonEmpty(entry["inputId"]) ?? nonEmpty(entry["id"])
                let outcome = ((entry["outcome"] as? String) ?? "").lowercased()
                if let rid, let inputID {
                    if outcome == "accepted" {
                        bindInput(inputID, to: rid)
                    } else {
                        var wm = runWatermarks[rid] ?? RunWatermarks()
                        wm.inputs.removeAll { $0 == inputID }
                        wm.answered.remove(inputID)
                        runWatermarks[rid] = wm
                    }
                }

            case "user.notified":
                let rid = nonEmpty(entry["runId"])
                let kind = ((entry["kind"] as? String) ?? "").lowercased()
                let source = nonEmpty(entry["source"])?.lowercased()
                let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if let rid, kind == "result", source == "session", !text.isEmpty, !isPlaceholder(text) {
                    var wm = runWatermarks[rid] ?? RunWatermarks()
                    let atKey = (entry["at"] as? String) ?? String(index)
                    let key = "\(atKey)\u{0000}\(text)"
                    if wm.results.insert(key).inserted {
                        if let owed = wm.inputs.first(where: { !wm.answered.contains($0) }) {
                            wm.answered.insert(owed)
                        }
                    }
                    runWatermarks[rid] = wm
                }

            case "item.completed":
                if let nested = entry["item"] as? [String: Any],
                   ((nested["type"] as? String) ?? "").lowercased() == "assistant_message" {
                    let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? activeRunID
                    if isRunAnswered(rid) {
                        hiddenCompletedIndices.insert(index)
                    }
                }

            default:
                break
            }
        }

        // Pass 2: collect visible completed assistant messages per run for user.notified mirror dedup.
        var completedAssistantTextsByRun: [String: [String]] = [:]
        var userNotifiedEntries: [(index: Int, entry: UserNotifiedEntry)] = []
        var currentRunForPass2: String?
        var lastKnownDate = Date()

        for (index, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            let (entryCreatedAt, entryUpdatedAt) = LiveGoatCoreClientProjections.parseDates(entry)
            let resolvedDate = entryCreatedAt ?? entryUpdatedAt ?? lastKnownDate
            if entryCreatedAt != nil || entryUpdatedAt != nil { lastKnownDate = resolvedDate }

            if tag == "run.started", let rid = nonEmpty(entry["runId"]) {
                currentRunForPass2 = rid
            } else if tag == "run.finished" {
                let rid = nonEmpty(entry["runId"])
                if rid == nil || rid == currentRunForPass2 { currentRunForPass2 = nil }
            } else if tag == "item.completed",
                      !hiddenCompletedIndices.contains(index),
                      let nested = entry["item"] as? [String: Any],
                      ((nested["type"] as? String) ?? "").lowercased() == "assistant_message" {
                let text = ((nested["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? currentRunForPass2
                if let rid, !text.isEmpty, !isPlaceholder(text) {
                    completedAssistantTextsByRun[rid, default: []].append(text)
                }
            } else if tag == "user.notified" {
                let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"]) ?? UInt64(index + 1)
                userNotifiedEntries.append((
                    index: index,
                    entry: UserNotifiedEntry(
                        seq: seq,
                        runID: nonEmpty(entry["runId"]),
                        kind: ((entry["kind"] as? String) ?? "result").lowercased(),
                        source: nonEmpty(entry["source"])?.lowercased(),
                        text: text,
                        createdAt: resolvedDate
                    )
                ))
            }
        }

        let trimmedStreamingOverride = activeMarkdownOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let activeStreamingTexts: [String] = {
            guard let trimmedStreamingOverride, !trimmedStreamingOverride.isEmpty,
                  !(sawRunLifecycle && activeRunID == nil),
                  !isRunAnswered(activeRunID),
                  !isPlaceholder(trimmedStreamingOverride) else {
                return []
            }
            return [trimmedStreamingOverride]
        }()

        let selectedUserNotifiedIndices = selectUserNotifiedIndices(
            entries: userNotifiedEntries,
            completedAssistantTextsByRun: completedAssistantTextsByRun,
            activeRunID: activeRunID,
            activeStreamingTexts: activeStreamingTexts
        )

        // Pass 3: emit ordered GoatBotChatRow list and open approvals (guaranteeing unique row IDs).
        var rows: [GoatBotChatRow] = []
        rows.reserveCapacity(rawEntries.count)
        var seenRowIDs: Set<String> = []
        func uniqueRowID(_ base: String, seq: UInt64?, index: Int) -> String {
            if seenRowIDs.insert(base).inserted { return base }
            let withSeq = "\(base):\(seq.map(String.init) ?? String(index))"
            if seenRowIDs.insert(withSeq).inserted { return withSeq }
            let withIdx = "\(withSeq):\(index)"
            seenRowIDs.insert(withIdx)
            return withIdx
        }
        var openApprovalsByID: [String: GoatBotApproval] = [:]
        var approvalOrder: [String] = []
        var pass3RunID: String?
        lastKnownDate = Date()

        for (index, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
            let (entryCreatedAt, entryUpdatedAt) = LiveGoatCoreClientProjections.parseDates(entry)
            let resolvedDate = entryCreatedAt ?? entryUpdatedAt ?? lastKnownDate
            if entryCreatedAt != nil || entryUpdatedAt != nil { lastKnownDate = resolvedDate }

            switch tag {
            case "run.started":
                if let rid = nonEmpty(entry["runId"]) { pass3RunID = rid }

            case "run.finished":
                let rid = nonEmpty(entry["runId"])
                if rid == nil || rid == pass3RunID { pass3RunID = nil }

            case "request.opened", "request_opened":
                let kind = ((entry["kind"] as? String) ?? "").lowercased()
                // Only `approval` and `signin` are approvable (`P1-07`).
                guard kind == "approval" || kind == "signin" else { continue }
                guard let reqID = nonEmpty(entry["requestId"]) ?? nonEmpty(entry["id"]) else { continue }
                let itemObj = entry["item"] as? [String: Any]
                let approvalObj = entry["approval"] as? [String: Any]
                let rawKind = (
                    (itemObj?["requestKind"] as? String)
                        ?? (approvalObj?["kind"] as? String)
                        ?? (entry["requestKind"] as? String)
                        ?? kind
                ).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                // `codex-hooks` is a non-approvable notice (`turn_item/types.rs:210-214`).
                if rawKind == "codex-hooks" || rawKind == "codex_hooks" { continue }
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
                    ?? nonEmpty(entry["context"])
                    ?? nonEmpty(entry["summary"])
                    ?? nonEmpty(entry["text"])
                let reason = nonEmpty(itemObj?["reason"]) ?? nonEmpty(approvalObj?["reason"]) ?? nonEmpty(entry["reason"])
                let title = nonEmpty(entry["summary"])
                    ?? nonEmpty(entry["title"])
                    ?? nonEmpty(itemObj?["title"])
                    ?? nonEmpty(approvalObj?["title"])
                    ?? "Approval required"
                if openApprovalsByID[reqID] == nil { approvalOrder.append(reqID) }
                openApprovalsByID[reqID] = GoatBotApproval(
                    requestID: reqID,
                    threadTitle: title,
                    requestKind: requestKind,
                    detail: detail,
                    reason: reason,
                    canOperate: canOperate
                )

            case "request.resolved", "request_resolved":
                if let reqID = nonEmpty(entry["requestId"]) ?? nonEmpty(entry["id"]) {
                    openApprovalsByID.removeValue(forKey: reqID)
                }

            case "input.accepted":
                let inputID = nonEmpty(entry["inputId"]) ?? nonEmpty(entry["id"])
                if let inputID, coveredInputIDs.contains(inputID) || suppressedInputIDs.contains(inputID) {
                    continue
                }
                guard isPersonInput(entry) else { continue }
                let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
                let displayText = text.isEmpty ? attachmentFallbackText(attachments) : text
                guard !displayText.isEmpty else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                let baseID = inputID ?? seq.map { "seq-\($0)" } ?? "in-\(index)"
                rows.append(GoatBotChatRow(
                    id: uniqueRowID(baseID, seq: seq, index: index),
                    kind: .user,
                    text: displayText,
                    createdAt: resolvedDate,
                    isStreaming: false,
                    delivery: .sent
                ))

            case "user.notified":
                guard selectedUserNotifiedIndices.contains(index) else { continue }
                let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"]) ?? UInt64(index + 1)
                let source = nonEmpty(entry["source"])?.lowercased()
                let kind = ((entry["kind"] as? String) ?? "result").lowercased()
                let isProactive = source == "proactive" || (kind == "notice" && source == "routine")
                rows.append(GoatBotChatRow(
                    id: uniqueRowID("user-notified:\(seq)", seq: seq, index: index),
                    kind: .bot,
                    text: text,
                    createdAt: resolvedDate,
                    isStreaming: false,
                    isProactive: isProactive,
                    isFailure: false
                ))

            case "item.completed":
                guard let nested = entry["item"] as? [String: Any] else { continue }
                let itemType = ((nested["type"] as? String) ?? "").lowercased()
                let (itemCreated, itemUpdated) = LiveGoatCoreClientProjections.parseDates(nested)
                let itemDate = itemCreated ?? itemUpdated ?? resolvedDate
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                let itemID = nonEmpty(nested["id"]) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"

                switch itemType {
                case "user_message":
                    let msgID = nonEmpty(nested["messageId"]) ?? itemID
                    let createdBy = ((nested["createdBy"] as? String) ?? "").lowercased()
                    if createdBy == "system" || createdBy == "agent" || createdBy == "t3code" || createdBy == "automation"
                        || nonPersonInputIDs.contains(msgID) || nonPersonInputIDs.contains(itemID)
                        || nonEmpty(nested["senderThreadId"]) != nil {
                        continue
                    }
                    let text = ((nested["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(nested["attachments"])
                    let displayText = text.isEmpty ? attachmentFallbackText(attachments) : text
                    guard !displayText.isEmpty else { continue }
                    rows.append(GoatBotChatRow(
                        id: uniqueRowID(msgID, seq: seq, index: index),
                        kind: .user,
                        text: displayText,
                        createdAt: itemDate,
                        isStreaming: false,
                        delivery: .sent
                    ))

                case "assistant_message", "proposed_plan":
                    guard !hiddenCompletedIndices.contains(index) else { continue }
                    let rawText = (nested["text"] as? String) ?? (nested["markdown"] as? String) ?? ""
                    let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty, !isPlaceholder(trimmed) else { continue }
                    let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? pass3RunID
                    let isFinished = rid.map { finishedRunIDs.contains($0) } ?? false
                    let isStreaming = isFinished ? false : ((nested["streaming"] as? Bool) ?? false)
                    rows.append(GoatBotChatRow(
                        id: uniqueRowID(itemID, seq: seq, index: index),
                        kind: .bot,
                        text: rawText,
                        createdAt: itemDate,
                        isStreaming: isStreaming
                    ))

                default:
                    break
                }

            case "user", "user_message":
                let text = ((entry["text"] as? String) ?? (entry["body"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
                let displayText = text.isEmpty ? attachmentFallbackText(attachments) : text
                guard !displayText.isEmpty else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                let baseID = nonEmpty(entry["id"]) ?? seq.map { "seq-\($0)" } ?? "msg-\(index)"
                rows.append(GoatBotChatRow(id: uniqueRowID(baseID, seq: seq, index: index), kind: .user, text: displayText, createdAt: resolvedDate, delivery: .sent))

            case "assistant", "assistant_message":
                let rawText = (entry["text"] as? String) ?? (entry["body"] as? String) ?? ""
                let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !trimmed.isEmpty, !isPlaceholder(trimmed) else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                let baseID = nonEmpty(entry["id"]) ?? seq.map { "seq-\($0)" } ?? "msg-\(index)"
                rows.append(GoatBotChatRow(
                    id: uniqueRowID(baseID, seq: seq, index: index),
                    kind: .bot,
                    text: rawText,
                    createdAt: resolvedDate,
                    isStreaming: (entry["streaming"] as? Bool) ?? (entry["isStreaming"] as? Bool) ?? false
                ))

            default:
                break
            }
        }

        let hasOpenRun = activeRunID != nil
        if let activeMarkdownOverride,
           let trimmed = trimmedStreamingOverride,
           !trimmed.isEmpty,
           !(sawRunLifecycle && !hasOpenRun),
           !isRunAnswered(activeRunID),
           !isPlaceholder(trimmed) {
            let lastBotMatches = rows.last(where: { $0.kind == .bot })?.text
                .trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
            if let lastStreamingIdx = rows.lastIndex(where: { $0.kind == .bot && $0.isStreaming }) {
                rows[lastStreamingIdx].text = activeMarkdownOverride
            } else if !lastBotMatches {
                rows.append(GoatBotChatRow(
                    id: "streaming-tail",
                    kind: .bot,
                    text: activeMarkdownOverride,
                    createdAt: Date(),
                    isStreaming: true
                ))
            }
        }

        let turnRunning = sawRunLifecycle ? hasOpenRun : (trimmedStreamingOverride?.isEmpty == false)
        let approvals = approvalOrder.compactMap { openApprovalsByID[$0] }
        return GoatBotChatSnapshot(
            botID: botID,
            chatID: chatID,
            rows: rows,
            approvals: approvals,
            liveStatus: turnRunning ? .working : nil,
            turnRunning: turnRunning
        )
    }

    // MARK: - Helpers

    private static func selectUserNotifiedIndices(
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
                    let allowSuffixMirror = entry.kind == "result"
                    if let matchIdx = completed.firstIndex(where: { candidate in
                        allowSuffixMirror ? isFinalTextMirror(assistantText: candidate, notifiedText: entry.text) : candidate == entry.text
                    }) {
                        completed.remove(at: matchIdx)
                        remainingByRun[rid] = completed
                        continue
                    }
                }
                if rid == activeRunID, let streamIdx = remainingStreaming.firstIndex(of: entry.text) {
                    remainingStreaming.remove(at: streamIdx)
                    continue
                }
            }
            selected.insert(pair.index)
        }
        return selected
    }

    /// Matches `guards::final_text` (`threadProjectionUserNotified.ts:346-354`).
    private static func isFinalTextMirror(assistantText: String, notifiedText: String) -> Bool {
        if assistantText == notifiedText { return true }
        guard assistantText.count > notifiedText.count, assistantText.hasSuffix(notifiedText) else {
            return false
        }
        let prefixEnd = assistantText.index(assistantText.endIndex, offsetBy: -notifiedText.count)
        let prefixRaw = assistantText[..<prefixEnd]
        guard let lastChar = prefixRaw.last, lastChar.isWhitespace else { return false }
        let prefix = prefixRaw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let endChar = prefix.last else { return false }
        return sentenceEndCharacters.contains(endChar)
    }

    private static func isPersonInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").lowercased()
        if createdBy == "agent" || createdBy == "system" || createdBy == "t3code" || createdBy == "automation" {
            return false
        }
        if let from = entry["from"] as? [String: Any] {
            let kind = ((from["kind"] as? String) ?? "").lowercased()
            if !humanSourceKinds.contains(kind) { return false }
        }
        if nonEmpty(entry["senderThreadId"]) != nil { return false }
        return true
    }

    private static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        guard !attachments.isEmpty else { return "" }
        let names = attachments.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !names.isEmpty {
            return names.joined(separator: ", ")
        }
        return attachments.count == 1 ? "1 attachment" : "\(attachments.count) attachments"
    }

    private static func isPlaceholder(_ text: String) -> Bool {
        placeholderReplies.contains(text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
