import Foundation

/// Dedicated GOAT Bot thread page (`HostFrame::Page` `lines: Vec<LogLine>`) projection matching RN
/// `packages/client-runtime/src/goat2/threadProjection.ts`, `threadProjectionUserNotified.ts`, and
/// `botInputNotice.ts`:
/// - `user.notified` (`ack` / `result` / `notice`) ALWAYS projects as `.bot` (NEVER `.user`).
/// - Drops non-person/provider/MCP/system/notice `user_message` echoes so bot prose never lands in `.user`.
/// - Deduplicates `source == "session"` `user.notified` mirrors and hides post-result closing chatter.
/// - Recovers checkpoint open approvals, projects artifacts & failure rows, and returns pagination metadata.
enum GoatBotPageProjection {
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
        var openQuestionsByID: [String: GoatBotQuestionRequest] = [:]
        var questionOrder: [String] = []
        var resolvedRequestIDs: Set<String> = []
        var pass3RunID: String?
        var activePhaseHint: GoatBotLivePhase = .working
        var rowRunIDByRowID: [String: String] = [:]
        var unacceptedUserRowIDs: Set<String> = []
        var activeWorkByID: [String: GoatBotActiveWorkItem] = [:]
        var activeWorkOrder: [String] = []
        var stepsBuilder = GoatBotActivityStretchBuilder()

        func recordOpenQuestion(_ obj: [String: Any], isCheckpoint: Bool = false) {
            guard let parsed = GoatBotQuestionProjection.parsePendingQuestion(
                obj,
                isCheckpoint: isCheckpoint,
                canOperate: canOperate
            ) else { return }
            guard !resolvedRequestIDs.contains(parsed.requestID) else { return }
            if openQuestionsByID[parsed.requestID] == nil {
                questionOrder.append(parsed.requestID)
                openQuestionsByID[parsed.requestID] = parsed
            } else if GoatBotQuestionProjection.isRicher(incoming: parsed, existing: openQuestionsByID[parsed.requestID]) {
                openQuestionsByID[parsed.requestID] = parsed
            }
        }

        func recordActiveWork(id: String, title: String?, threadID: String?, machineID: String?, status: String) {
            updateActiveWork(
                id: id, title: title, threadID: threadID, machineID: machineID,
                defaultMachineID: botMachineID, status: status,
                byID: &activeWorkByID, order: &activeWorkOrder
            )
        }

        func recordOpenApproval(_ obj: [String: Any], isCheckpoint: Bool = false) {
            guard let approval = parseOpenApproval(obj, isCheckpoint: isCheckpoint, canOperate: canOperate),
                  !resolvedRequestIDs.contains(approval.requestID) else {
                return
            }
            if openApprovalsByID[approval.requestID] == nil { approvalOrder.append(approval.requestID) }
            openApprovalsByID[approval.requestID] = approval
        }

        for (index, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
            let resolvedDate = resolvedDates[index]

            switch tag {
            case "checkpoint":
                if let fold = entry["fold"] as? [String: Any] {
                    for key in ["openRequests", "pendingRequests", "openApprovals"] {
                        for openReq in (fold[key] as? [[String: Any]]) ?? [] {
                            recordOpenApproval(openReq, isCheckpoint: true)
                            recordOpenQuestion(openReq, isCheckpoint: true)
                        }
                    }
                    if let map = fold["openRequests"] as? [String: Any] {
                        for value in map.values {
                            if let openReq = value as? [String: Any] {
                                recordOpenApproval(openReq, isCheckpoint: true)
                                recordOpenQuestion(openReq, isCheckpoint: true)
                            }
                        }
                    }
                    for key in ["activeTasks", "runningTasks", "activeWork"] {
                        recordCheckpointActiveTasks(
                            fold[key] as? [[String: Any]],
                            defaultMachineID: botMachineID,
                            byID: &activeWorkByID,
                            order: &activeWorkOrder
                        )
                    }
                }
            case "task.created", "task.started", "task.updated", "task.progress", "task.completed", "task.failed", "task.cancelled", "task.stopped":
                recordTaskLifecycleEntry(
                    tag: tag, entry: entry, defaultMachineID: botMachineID,
                    byID: &activeWorkByID, order: &activeWorkOrder
                )
            case "thread.launched":
                if let launchedThreadID = nonEmpty(entry["threadId"]) ?? nonEmpty(entry["childThreadId"]),
                   let status = nonEmpty(entry["status"]) {
                    recordActiveWork(
                        id: launchedThreadID, title: nonEmpty(entry["title"]),
                        threadID: launchedThreadID,
                        machineID: nonEmpty(entry["environmentId"]) ?? nonEmpty(entry["machineId"]),
                        status: status
                    )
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
            case "event", "bot.proposal", "bot_proposal":
                if let proposalObj = (entry["botProposal"] as? [String: Any])
                    ?? (entry["proposal"] as? [String: Any])
                    ?? (tag != "event" ? entry : nil),
                   let proposal = GoatBotProposalProjection.parse(proposalObj) {
                    let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                    rows.append(GoatBotChatRow(
                        id: uniqueRowID("proposal:\(proposal.proposalID)", seq: seq, index: index),
                        kind: .proposal(proposal), text: proposal.name, createdAt: resolvedDate, isStreaming: false
                    ))
                }
            case "request.opened", "request_opened":
                recordOpenApproval(entry)
                recordOpenQuestion(entry)
            case "request.resolved", "request_resolved":
                if let reqID = nonEmpty(entry["requestId"]) ?? nonEmpty(entry["id"]) {
                    resolvedRequestIDs.insert(reqID)
                    openApprovalsByID.removeValue(forKey: reqID)
                    openQuestionsByID.removeValue(forKey: reqID)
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
                stepsBuilder.flushBeforeBotRow(id: rowID)
                let inlineOptions = GoatBotQuestionProjection.parseInlineOptions(from: entry)
                rows.append(GoatBotChatRow(
                    id: rowID, kind: .bot,
                    text: text, createdAt: resolvedDate, isStreaming: false, isProactive: isProactive, isFailure: false,
                    options: inlineOptions
                ))
            case "item.started":
                guard let nested = entry["item"] as? [String: Any] else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
                let itemID = nonEmpty(nested["id"]) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"
                let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? pass3RunID
                if let step = GoatBotPageStepsProjection.parseStep(
                    nested: nested, entry: entry, itemID: itemID, at: resolvedDate, runID: rid, isStartedOnly: true
                ) {
                    stepsBuilder.recordStep(step)
                    activePhaseHint = .working
                }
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
                    stepsBuilder.flushBeforeBotRow(id: rowID)
                    let inlineOptions = GoatBotQuestionProjection.parseInlineOptions(from: nested)
                    rows.append(GoatBotChatRow(
                        id: rowID, kind: .bot,
                        text: rawText, createdAt: itemDate, isStreaming: isStreaming, isFailure: isFailure,
                        options: inlineOptions
                    ))
                case "user_input_request":
                    if let parsed = GoatBotQuestionProjection.parseCompletedUserInputItem(
                        nested,
                        entry: entry,
                        canOperate: canOperate
                    ), !resolvedRequestIDs.contains(parsed.requestID) {
                        if openQuestionsByID[parsed.requestID] == nil {
                            questionOrder.append(parsed.requestID)
                            openQuestionsByID[parsed.requestID] = parsed
                        } else if GoatBotQuestionProjection.isRicher(incoming: parsed, existing: openQuestionsByID[parsed.requestID]) {
                            openQuestionsByID[parsed.requestID] = parsed
                        }
                    }
                case "artifact":
                    if let ref = decodeArtifactRef(nested, defaultMachineID: botMachineID) {
                        rows.append(GoatBotChatRow(
                            id: uniqueRowID("artifact:\(ref.artifactID):\(ref.version ?? 0)", seq: seq, index: index),
                            kind: .artifact(ref), text: ref.title, createdAt: itemDate, isStreaming: false
                        ))
                    }
                case "reasoning", "thinking":
                    if GoatBotPageStepsProjection.hasDeferredEarlierWork(nested) { stepsBuilder.recordEarlierWork() }
                    activePhaseHint = .thinking
                case "tool_call", "command_execution", "file_change", "mcp_tool_call",
                     "file_search", "web_search", "dynamic_tool", "thread_created":
                    if GoatBotPageStepsProjection.hasDeferredEarlierWork(nested) { stepsBuilder.recordEarlierWork() }
                    let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? pass3RunID
                    if let step = GoatBotPageStepsProjection.parseStep(
                        nested: nested, entry: entry, itemID: itemID, at: itemDate, runID: rid, isStartedOnly: false
                    ) { stepsBuilder.recordStep(step) }
                    activePhaseHint = .working
                case "channel_task_chip", "task_chip", "subagent", "notification", "event", "bot_proposal":
                    if let proposalObj = (nested["botProposal"] as? [String: Any])
                        ?? (nested["proposal"] as? [String: Any])
                        ?? (itemType == "bot_proposal" ? nested : nil),
                       let proposal = GoatBotProposalProjection.parse(proposalObj) {
                        rows.append(GoatBotChatRow(
                            id: uniqueRowID("proposal:\(proposal.proposalID)", seq: seq, index: index),
                            kind: .proposal(proposal), text: proposal.name, createdAt: itemDate, isStreaming: false
                        ))
                        continue
                    }
                    if let host = GoatBotPageStepsProjection.parseElsewhereHost(nested, botMachineID: botMachineID) {
                        stepsBuilder.recordElsewhere(host: host)
                    } else if itemType == "subagent" {
                        let rid = nonEmpty(entry["runId"]) ?? nonEmpty(nested["runId"]) ?? pass3RunID
                        if let step = GoatBotPageStepsProjection.parseStep(
                            nested: nested, entry: entry, itemID: itemID, at: itemDate, runID: rid, isStartedOnly: false
                        ) { stepsBuilder.recordStep(step) }
                    }
                    if itemType != "notification",
                       let tid = nonEmpty(nested["taskId"]) ?? nonEmpty(nested["threadId"]) ?? nonEmpty(nested["id"]) {
                        let workerObj = nested["worker"] as? [String: Any]
                        let wThread = nonEmpty(nested["workerThreadId"]) ?? nonEmpty(workerObj?["threadId"]) ?? nonEmpty(nested["threadId"])
                        let wEnv = nonEmpty(nested["environmentId"]) ?? nonEmpty(workerObj?["environmentId"])
                        let status = nonEmpty(nested["status"]) ?? "running"
                        recordActiveWork(id: tid, title: nonEmpty(nested["title"]) ?? nonEmpty(nested["name"]), threadID: wThread, machineID: wEnv, status: status)
                    }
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
                let anchoredDate = rows.last?.createdAt ?? fallbackNow
                rows.append(GoatBotChatRow(
                    id: "streaming-tail", kind: .bot, text: activeMarkdownOverride,
                    createdAt: anchoredDate, isStreaming: true
                ))
            }
        }

        // RN `rows.ts:1011-1033` backward-pass read-receipt correlation.
        correlateUserReadReceipts(
            rows: &rows,
            rowRunIDByRowID: rowRunIDByRowID,
            unacceptedUserRowIDs: unacceptedUserRowIDs
        )

        let turnRunning = sawRunLifecycle ? hasOpenRun : (trimmedStreamingOverride?.isEmpty == false)
        let approvals = approvalOrder.compactMap { openApprovalsByID[$0] }
        let questions = questionOrder.compactMap { openQuestionsByID[$0] }
        let activeWork = activeWorkOrder.compactMap { activeWorkByID[$0] }
        let activityPlacement = stepsBuilder.finish(turnRunning: turnRunning)
        let derivedLiveStatus: GoatBotLivePhase? = turnRunning
            ? ((trimmedStreamingOverride?.isEmpty == false) ? .working : activePhaseHint) : nil
        return GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: rows, approvals: approvals,
            questions: questions,
            liveStatus: derivedLiveStatus, turnRunning: turnRunning,
            hasMoreHistory: hasMoreHistory, oldestSeq: oldestSeq,
            activeWork: activeWork,
            activityPlacement: activityPlacement
        )
    }
}
