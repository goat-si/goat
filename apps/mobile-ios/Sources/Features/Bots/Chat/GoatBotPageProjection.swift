import Foundation

/// Dedicated GOAT Bot thread page (`HostFrame::Page` `lines: Vec<LogLine>`) projection matching RN
/// `packages/client-runtime/src/goat2/threadProjection.ts`, `threadProjectionUserNotified.ts`, and
/// `botInputNotice.ts`:
/// - `user.notified` (`ack` / `result` / `notice`) ALWAYS projects as `.bot` (NEVER `.user`).
/// - Drops non-person/provider/MCP/system/notice `user_message` echoes so bot prose never lands in `.user`.
/// - Deduplicates `source == "session"` `user.notified` mirrors and hides post-result closing chatter.
/// - Recovers checkpoint open approvals, projects artifacts & failure rows, and returns pagination metadata.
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
        let unsortedEntries = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []
        // Sort by ascending `seq` while preserving original wire order when `seq` is absent.
        let rawEntries: [[String: Any]] = unsortedEntries.enumerated().sorted { lhs, rhs in
            let lSeq = LiveGoatCoreClientProjections.uint64Value(lhs.element["seq"])
            let rSeq = LiveGoatCoreClientProjections.uint64Value(rhs.element["seq"])
            if let lSeq, let rSeq, lSeq != rSeq { return lSeq < rSeq }
            return lhs.offset < rhs.offset
        }.map(\.element)
        let hasMoreHistory = (pageObj?["hasMore"] as? Bool) ?? (root?["hasMore"] as? Bool) ?? false
        let oldestSeq = LiveGoatCoreClientProjections.uint64Value(pageObj?["nextBefore"])
            ?? LiveGoatCoreClientProjections.uint64Value(root?["nextBefore"])
            ?? rawEntries.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
        let botMachineID = HostScopedThreadID.parse(botID)?.environmentID

        // Pre-parse dates once per entry instead of re-parsing in Pass 2 and Pass 3.
        let fallbackNow = Date()
        var resolvedDates: [Date] = []
        resolvedDates.reserveCapacity(rawEntries.count)
        var runningDate = fallbackNow
        for entry in rawEntries {
            let (c, u) = LiveGoatCoreClientProjections.parseDates(entry)
            if let d = c ?? u { runningDate = d }
            resolvedDates.append(runningDate)
        }

        let (coveredInputIDs, suppressedInputIDs) = LiveGoatCoreClientProjections.collectCoveredAndSuppressedInputIDs(from: rawEntries)

        // Pass 1: track run lifecycle, person vs non-person inputs, and result watermarks in log order.
        var nonPersonInputIDs: Set<String> = []
        var readAtByInputID: [String: Date] = [:]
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
            if !wm.inputs.contains(inputID) { wm.inputs.append(inputID) }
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
                        for id in (fold["activeRunInputIds"] as? [String]) ?? [] {
                            bindInput(id, to: rid)
                            if readAtByInputID[id] == nil { readAtByInputID[id] = resolvedDates[index] }
                        }
                        for q in steered {
                            if let qid = nonEmpty(q["inputId"]) {
                                bindInput(qid, to: rid)
                                if readAtByInputID[qid] == nil { readAtByInputID[qid] = resolvedDates[index] }
                            }
                        }
                    }
                }
            case "input.accepted":
                let inputID = nonEmpty(entry["inputId"]) ?? nonEmpty(entry["id"]) ?? ""
                if !inputID.isEmpty, !isPersonInput(entry) { nonPersonInputIDs.insert(inputID) }
            case "run.started":
                sawRunLifecycle = true
                if let rid = nonEmpty(entry["runId"]) {
                    activeRunID = rid
                    knownRunIDs.insert(rid)
                    for id in (entry["inputIds"] as? [String]) ?? [] {
                        bindInput(id, to: rid)
                        if readAtByInputID[id] == nil { readAtByInputID[id] = resolvedDates[index] }
                    }
                }
            case "run.finished":
                sawRunLifecycle = true
                if let rid = nonEmpty(entry["runId"]) {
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
                        if readAtByInputID[inputID] == nil { readAtByInputID[inputID] = resolvedDates[index] }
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
                    if wm.results.insert("\(atKey)\u{0000}\(text)").inserted,
                       let owed = wm.inputs.first(where: { !wm.answered.contains($0) }) {
                        wm.answered.insert(owed)
                    }
                    runWatermarks[rid] = wm
                }
            case "item.completed":
                if let nested = entry["item"] as? [String: Any],
                   ((nested["type"] as? String) ?? "").lowercased() == "assistant_message" {
                    let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? activeRunID
                    if isRunAnswered(rid) { hiddenCompletedIndices.insert(index) }
                }
            default:
                break
            }
        }

        // Pass 2: collect visible completed assistant messages per run for user.notified mirror dedup.
        var completedAssistantTextsByRun: [String: [String]] = [:]
        var userNotifiedEntries: [(index: Int, entry: UserNotifiedEntry)] = []
        var currentRunForPass2: String?

        for (index, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            let resolvedDate = resolvedDates[index]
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
                        runID: nonEmpty(entry["runId"]) ?? currentRunForPass2,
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
                  !isPlaceholder(trimmedStreamingOverride) else { return [] }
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
        var activePhaseHint: GoatBotLivePhase = .working
        var rowRunIDByRowID: [String: String] = [:]
        var unacceptedUserRowIDs: Set<String> = []

        func recordOpenApproval(_ obj: [String: Any], isCheckpoint: Bool = false) {
            let kind = ((obj["kind"] as? String) ?? "").lowercased()
            if isCheckpoint {
                // Checkpoints may serialize `openApprovals` with empty or inner request kinds (`command`, `file`, ...);
                // still exclude non-approval request kinds (`question`, `decision`, `usage_limit`).
                guard kind != "question" && kind != "decision" && kind != "usage_limit" else { return }
            } else {
                // On `request.opened`, only `approval` and `signin` are approvable (`P1-07`).
                guard kind == "approval" || kind == "signin" else { return }
            }
            guard let reqID = nonEmpty(obj["requestId"]) ?? nonEmpty(obj["id"]) else { return }
            let itemObj = obj["item"] as? [String: Any]
            let approvalObj = obj["approval"] as? [String: Any]
            let rawKind = (
                (itemObj?["requestKind"] as? String)
                    ?? (approvalObj?["kind"] as? String)
                    ?? (obj["requestKind"] as? String)
                    ?? kind
            ).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            // `codex-hooks` is a non-approvable notice (`turn_item/types.rs:210-214`).
            if rawKind == "codex-hooks" || rawKind == "codex_hooks" { return }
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
            if openApprovalsByID[reqID] == nil { approvalOrder.append(reqID) }
            openApprovalsByID[reqID] = GoatBotApproval(
                requestID: reqID, threadTitle: title, requestKind: requestKind,
                detail: detail, reason: reason, canOperate: canOperate
            )
        }

        for (index, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
            let resolvedDate = resolvedDates[index]

            switch tag {
            case "checkpoint":
                if let fold = entry["fold"] as? [String: Any] {
                    for key in ["openRequests", "pendingRequests", "openApprovals"] {
                        for openReq in (fold[key] as? [[String: Any]]) ?? [] { recordOpenApproval(openReq, isCheckpoint: true) }
                    }
                    if let map = fold["openRequests"] as? [String: Any] {
                        for value in map.values { if let openReq = value as? [String: Any] { recordOpenApproval(openReq, isCheckpoint: true) } }
                    }
                }
            case "run.started":
                if let rid = nonEmpty(entry["runId"]) { pass3RunID = rid }
                activePhaseHint = .thinking
            case "run.finished":
                let rid = nonEmpty(entry["runId"])
                if rid == nil || rid == pass3RunID { pass3RunID = nil }
            case "turn.failed", "run.failed":
                let errText = nonEmpty(entry["message"]) ?? nonEmpty(entry["error"])
                    ?? nonEmpty((entry["error"] as? [String: Any])?["message"])
                if let errText, !isPlaceholder(errText) {
                    let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                    let baseID = nonEmpty(entry["id"]) ?? seq.map { "fail-\($0)" } ?? "fail-\(index)"
                    rows.append(GoatBotChatRow(
                        id: uniqueRowID(baseID, seq: seq, index: index), kind: .bot,
                        text: errText, createdAt: resolvedDate, isStreaming: false, isFailure: true
                    ))
                }
            case "artifact.created", "artifact.updated":
                if let ref = decodeArtifactRef(entry, defaultMachineID: botMachineID) {
                    let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                    rows.append(GoatBotChatRow(
                        id: uniqueRowID("artifact:\(ref.artifactID):\(ref.version ?? 0)", seq: seq, index: index),
                        kind: .artifact(ref), text: ref.title, createdAt: resolvedDate, isStreaming: false
                    ))
                }
            case "request.opened", "request_opened":
                recordOpenApproval(entry)
            case "request.resolved", "request_resolved":
                if let reqID = nonEmpty(entry["requestId"]) ?? nonEmpty(entry["id"]) {
                    openApprovalsByID.removeValue(forKey: reqID)
                }
            case "input.accepted":
                let inputID = nonEmpty(entry["inputId"]) ?? nonEmpty(entry["id"])
                if let inputID, coveredInputIDs.contains(inputID) || suppressedInputIDs.contains(inputID) { continue }
                guard isPersonInput(entry) else { continue }
                let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if isBotInternalNoticeText(text) { continue }
                let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
                let displayText = text.isEmpty ? attachmentFallbackText(attachments) : text
                guard !displayText.isEmpty else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                let baseID = inputID ?? seq.map { "seq-\($0)" } ?? "in-\(index)"
                let rowID = uniqueRowID(baseID, seq: seq, index: index)
                let delivery: GoatBotDelivery = (inputID.flatMap { readAtByInputID[$0] }).map { .read(at: $0) } ?? .sent
                if let rid = nonEmpty(entry["runId"]) ?? pass3RunID { rowRunIDByRowID[rowID] = rid }
                rows.append(GoatBotChatRow(
                    id: rowID, kind: .user,
                    text: displayText, createdAt: resolvedDate, isStreaming: false, delivery: delivery
                ))
            case "user.notified":
                guard selectedUserNotifiedIndices.contains(index) else { continue }
                let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"]) ?? UInt64(index + 1)
                let source = nonEmpty(entry["source"])?.lowercased()
                let kind = ((entry["kind"] as? String) ?? "result").lowercased()
                let isProactive = source == "proactive" || (kind == "notice" && source == "routine")
                let rowID = uniqueRowID("user-notified:\(seq)", seq: seq, index: index)
                if let rid = nonEmpty(entry["runId"]) ?? pass3RunID { rowRunIDByRowID[rowID] = rid }
                rows.append(GoatBotChatRow(
                    id: rowID, kind: .bot,
                    text: text, createdAt: resolvedDate, isStreaming: false, isProactive: isProactive, isFailure: false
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
                    let creationSource = ((nested["creationSource"] as? String) ?? "").lowercased()
                    if createdBy == "system" || createdBy == "agent" || createdBy == "t3code" || createdBy == "automation"
                        || creationSource == "mcp"
                        || nonEmpty(nested["senderThreadId"]) != nil
                        || nonPersonInputIDs.contains(msgID) || nonPersonInputIDs.contains(itemID) {
                        continue
                    }
                    let text = ((nested["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    if isBotInternalNoticeText(text) { continue }
                    let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(nested["attachments"])
                    let displayText = text.isEmpty ? attachmentFallbackText(attachments) : text
                    guard !displayText.isEmpty else { continue }
                    let rowID = uniqueRowID(msgID, seq: seq, index: index)
                    let explicitReadAt = (nested["readAt"] as? String).flatMap(RFC3339FastParser.parseDate)
                    let inputIntent = ((nested["inputIntent"] as? String) ?? "").lowercased()
                    let statusStr = ((nested["status"] as? String) ?? "").lowercased()
                    let isUnaccepted = statusStr == "pending"
                        || inputIntent == "queued_turn"
                        || (inputIntent == "steer" && nested["completedAt"] == nil)
                    if isUnaccepted { unacceptedUserRowIDs.insert(rowID) }
                    let delivery: GoatBotDelivery = if let at = explicitReadAt
                        ?? readAtByInputID[msgID]
                        ?? readAtByInputID[itemID] {
                        .read(at: at)
                    } else {
                        .sent
                    }
                    if let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? pass3RunID {
                        rowRunIDByRowID[rowID] = rid
                    }
                    rows.append(GoatBotChatRow(
                        id: rowID, kind: .user,
                        text: displayText, createdAt: itemDate, isStreaming: false, delivery: delivery
                    ))
                case "assistant_message", "proposed_plan":
                    guard !hiddenCompletedIndices.contains(index) else { continue }
                    let rawText = (nested["text"] as? String) ?? (nested["markdown"] as? String) ?? ""
                    let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty, !isPlaceholder(trimmed) else { continue }
                    let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? pass3RunID
                    let isFinished = rid.map { finishedRunIDs.contains($0) } ?? false
                    let isStreaming = isFinished ? false : ((nested["streaming"] as? Bool) ?? false)
                    let isFailure = (nested["isFailure"] as? Bool) == true
                        || ((nested["status"] as? String)?.lowercased() == "failed")
                    let phaseRaw = ((nested["phase"] as? String) ?? "").lowercased()
                    if phaseRaw == "final_answer" || phaseRaw == "final" { activePhaseHint = .wrappingUp }
                    else if isStreaming { activePhaseHint = .working }
                    let rowID = uniqueRowID(itemID, seq: seq, index: index)
                    if let rid { rowRunIDByRowID[rowID] = rid }
                    rows.append(GoatBotChatRow(
                        id: rowID, kind: .bot,
                        text: rawText, createdAt: itemDate, isStreaming: isStreaming, isFailure: isFailure
                    ))
                case "artifact":
                    if let ref = decodeArtifactRef(nested, defaultMachineID: botMachineID) {
                        rows.append(GoatBotChatRow(
                            id: uniqueRowID("artifact:\(ref.artifactID):\(ref.version ?? 0)", seq: seq, index: index),
                            kind: .artifact(ref), text: ref.title, createdAt: itemDate, isStreaming: false
                        ))
                    }
                case "reasoning", "thinking":
                    activePhaseHint = .thinking
                case "tool_call", "command_execution", "file_change", "mcp_tool_call":
                    activePhaseHint = .working
                case "error", "turn_error":
                    let errText = nonEmpty(nested["message"]) ?? nonEmpty(nested["text"]) ?? ""
                    if !errText.isEmpty, !isPlaceholder(errText) {
                        rows.append(GoatBotChatRow(
                            id: uniqueRowID(itemID, seq: seq, index: index), kind: .bot,
                            text: errText, createdAt: itemDate, isStreaming: false, isFailure: true
                        ))
                    }
                default:
                    break
                }
            case "user", "user_message":
                guard isPersonInput(entry) else { continue }
                let text = ((entry["text"] as? String) ?? (entry["body"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if isBotInternalNoticeText(text) { continue }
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
                let isFailure = (entry["isFailure"] as? Bool) == true
                    || ((entry["status"] as? String)?.lowercased() == "failed")
                rows.append(GoatBotChatRow(
                    id: uniqueRowID(baseID, seq: seq, index: index), kind: .bot, text: rawText,
                    createdAt: resolvedDate,
                    isStreaming: (entry["streaming"] as? Bool) ?? (entry["isStreaming"] as? Bool) ?? false,
                    isFailure: isFailure
                ))
            default:
                break
            }
        }

        let hasOpenRun = activeRunID != nil
        if let activeMarkdownOverride, let trimmed = trimmedStreamingOverride, !trimmed.isEmpty,
           !(sawRunLifecycle && !hasOpenRun), !isRunAnswered(activeRunID), !isPlaceholder(trimmed) {
            let lastBotMatches = rows.last(where: { $0.kind == .bot })?.text
                .trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
            if let lastStreamingIdx = rows.lastIndex(where: { $0.kind == .bot && $0.isStreaming }) {
                rows[lastStreamingIdx].text = activeMarkdownOverride
            } else if !lastBotMatches {
                rows.append(GoatBotChatRow(
                    id: "streaming-tail", kind: .bot, text: activeMarkdownOverride,
                    createdAt: fallbackNow, isStreaming: true
                ))
            }
        }

        // RN `rows.ts:1011-1033` backward-pass read-receipt correlation:
        // upgrade accepted `.sent` user messages to `.read(at:)` when a subsequent bot reply
        // correlates via matching `runId` (or directly follows in flat non-runId logs).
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

        let turnRunning = sawRunLifecycle ? hasOpenRun : (trimmedStreamingOverride?.isEmpty == false)
        let approvals = approvalOrder.compactMap { openApprovalsByID[$0] }
        let derivedLiveStatus: GoatBotLivePhase? = turnRunning
            ? ((trimmedStreamingOverride?.isEmpty == false) ? .working : activePhaseHint) : nil
        return GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: rows, approvals: approvals,
            liveStatus: derivedLiveStatus, turnRunning: turnRunning,
            hasMoreHistory: hasMoreHistory, oldestSeq: oldestSeq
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

    private static func isFinalTextMirror(assistantText: String, notifiedText: String) -> Bool {
        if assistantText == notifiedText { return true }
        guard assistantText.count > notifiedText.count, assistantText.hasSuffix(notifiedText) else { return false }
        let prefixRaw = assistantText[..<assistantText.index(assistantText.endIndex, offsetBy: -notifiedText.count)]
        guard let lastChar = prefixRaw.last, lastChar.isWhitespace else { return false }
        guard let endChar = prefixRaw.trimmingCharacters(in: .whitespacesAndNewlines).last else { return false }
        return sentenceEndCharacters.contains(endChar)
    }

    private static func isPersonInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").lowercased()
        if createdBy == "agent" || createdBy == "system" || createdBy == "t3code" || createdBy == "automation" {
            return false
        }
        if ((entry["creationSource"] as? String) ?? "").lowercased() == "mcp" { return false }
        if let from = entry["from"] as? [String: Any] {
            let kind = ((from["kind"] as? String) ?? "").lowercased()
            if !humanSourceKinds.contains(kind) { return false }
        }
        return nonEmpty(entry["senderThreadId"]) == nil
    }

    private static func isBotInternalNoticeText(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.hasPrefix("[GOAT:") || t.hasPrefix("<remote_reports>") || t.hasPrefix("<remote_reports ")
            || t.hasPrefix("<goat_skill") || t.hasPrefix("Decision answered:")
            || t.hasPrefix("Decision expired:") || t.hasPrefix("Decision withdrawn:")
    }

    private static func decodeArtifactRef(_ entry: [String: Any], defaultMachineID: String?) -> GoatBotArtifactRef? {
        let obj = (entry["artifact"] as? [String: Any]) ?? entry
        guard let artifactID = nonEmpty(obj["artifactId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let title = nonEmpty(obj["title"]) ?? nonEmpty(obj["name"]) ?? artifactID
        let version: Int? = (obj["version"] as? Int) ?? (obj["version"] as? NSNumber)?.intValue
        let machineID = nonEmpty(obj["environmentId"]) ?? nonEmpty(obj["machineId"]) ?? defaultMachineID
        let machineLabel = nonEmpty(obj["machineLabel"]) ?? nonEmpty(obj["environmentLabel"]) ?? machineID ?? ""
        return GoatBotArtifactRef(artifactID: artifactID, title: title, version: version, machineLabel: machineLabel, machineID: machineID)
    }

    private static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        guard !attachments.isEmpty else { return "" }
        let names = attachments.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !names.isEmpty { return names.joined(separator: ", ") }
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
