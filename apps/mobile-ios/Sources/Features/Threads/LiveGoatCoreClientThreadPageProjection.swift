import Foundation

/// Thread page (`HostFrame::Page` `lines: Vec<LogLine>`) projection for `LiveGoatCoreClient`.
/// Enforces Pass 9 (`L9-02/04/05/06/09/10`), `#6650` (`Date?` + empty `timestampLabel`), and Round-3 E2E parity.
extension LiveGoatCoreClientProjections {
    static func projectThreadPage(
        json: String?,
        activeMarkdownOverride: String?,
        includeWorkItemsAsMessages: Bool = false
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let root = parseJSONObject(json)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let inheritedEntries = extractInheritedHistoryLines(from: pageObj, root: root)
        let unsortedEntries = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []
        return projectThreadPage(
            lines: unsortedEntries,
            inheritedLines: inheritedEntries,
            activeMarkdownOverride: activeMarkdownOverride,
            includeWorkItemsAsMessages: includeWorkItemsAsMessages
        )
    }

    static func projectThreadPage(
        lines unsortedEntries: [[String: Any]],
        inheritedLines inheritedEntries: [[String: Any]] = [],
        activeMarkdownOverride: String?,
        includeWorkItemsAsMessages: Bool = false
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let ownSortedEntries = sortedEntriesBySeqAscending(unsortedEntries)
        let rawEntries = inheritedEntries + ownSortedEntries

        var maxSeq: UInt64 = 0
        for entry in ownSortedEntries {
            if let seq = uint64Value(entry["seq"]), seq > maxSeq { maxSeq = seq }
        }
        var hostRequestIDByScopedItem: [String: String] = [:]
        var hostRequestIDByRunlessItem: [String: String] = [:]
        var finishedRunIDs: Set<String> = []
        let completedAssistantTextsByRun = collectCompletedAssistantTextsByRun(from: rawEntries)
        let inputAttributionByID = collectInputAttributions(from: rawEntries)
        let inputAttachmentsByID = collectInputAttachments(from: rawEntries)
        let contextRecordsByInputID = collectContextRecordsByInputID(from: rawEntries)
        func recordHostRequestItemMapping(from req: [String: Any]) {
            guard let reqID = (req["requestId"] as? String), !reqID.isEmpty else { return }
            let rawItem = req["item"] as? [String: Any]
            let itemID = (req["itemId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (rawItem?["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            guard let itemID else { return }
            let runID = (req["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            hostRequestIDByScopedItem["\(runID ?? "")\u{0000}\(itemID)"] = reqID
            if runID == nil { hostRequestIDByRunlessItem[itemID] = reqID }
        }
        for (idx, entry) in rawEntries.enumerated() {
            let tag = (entry["type"] as? String ?? "").lowercased()
            if tag == "run.finished",
               let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                finishedRunIDs.insert(rid)
            }
            if tag == "request.opened" || tag == "request_opened" {
                recordHostRequestItemMapping(from: entry)
            } else if idx >= inheritedEntries.count,
                      tag == "checkpoint",
                      let fold = entry["fold"] as? [String: Any],
                      let openReqs = fold["openRequests"] as? [[String: Any]] {
                for req in openReqs {
                    recordHostRequestItemMapping(from: req)
                }
            }
        }

        let (coveredInputIDs, suppressedInputIDs) = collectCoveredAndSuppressedInputIDs(from: rawEntries)

        var messages: [ThreadMessageItem] = []
        messages.reserveCapacity(rawEntries.count)
        var activeRunID: String?
        var sawRunLifecycle = false
        let inheritedCount = inheritedEntries.count

        let lastOwnCheckpointIndex: Int? = ownSortedEntries.lastIndex(where: {
            (($0["type"] as? String) ?? "").lowercased() == "checkpoint"
        }).map { inheritedCount + $0 }

        for (index, entry) in rawEntries.enumerated() {
            // Reset run tracking at the boundary from pre-fork inherited history to the child's own log
            // so a mid-run fork window never leaves `hasOpenRun == true` on an idle child thread.
            if index == inheritedCount && inheritedCount > 0 {
                activeRunID = nil
                sawRunLifecycle = false
            }
            let typeTag = (entry["type"] as? String ?? entry["role"] as? String ?? "").lowercased()
            if typeTag == "run.started", let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                sawRunLifecycle = true
                activeRunID = rid
            } else if typeTag == "run.finished" {
                sawRunLifecycle = true
                let finishedID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                if finishedID == nil || activeRunID == nil || activeRunID == finishedID {
                    activeRunID = nil
                }
            }
            if typeTag == "checkpoint" {
                // Only hydrate the latest own checkpoint's open requests so neither pre-fork parent checkpoints
                // nor superseded earlier checkpoints resurrect already-closed pending cards.
                if index >= inheritedCount, index == lastOwnCheckpointIndex {
                    hydrateCheckpointOpenRequests(entry, into: &messages)
                }
                continue
            }
            if typeTag == "request.resolved" || typeTag == "request_resolved" {
                applyRequestResolution(entry, into: &messages)
                continue
            }
            if ignoredLogLineTypes.contains(typeTag) { continue }
            if typeTag == "input.accepted" {
                let inputID = (entry["inputId"] as? String) ?? (entry["id"] as? String)
                if let inputID, coveredInputIDs.contains(inputID) || suppressedInputIDs.contains(inputID) {
                    continue
                }
            }

            let (entryCreatedAt, entryUpdatedAt) = parseDates(entry)
            if typeTag == "item.completed", let nested = entry["item"] as? [String: Any] {
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (nested["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? activeRunID
                projectCompletedTurnItem(
                    nested,
                    seq: uint64Value(entry["seq"]),
                    index: index,
                    runID: runID,
                    finishedRunIDs: finishedRunIDs,
                    inputAttributionByID: inputAttributionByID,
                    inputAttachmentsByID: inputAttachmentsByID,
                    contextRecordsByInputID: contextRecordsByInputID,
                    createdAt: parseDates(nested).createdAt ?? entryCreatedAt,
                    updatedAt: parseDates(nested).updatedAt ?? entryUpdatedAt,
                    hostRequestIDByScopedItem: hostRequestIDByScopedItem,
                    hostRequestIDByRunlessItem: hostRequestIDByRunlessItem,
                    includeWorkItemsAsMessages: includeWorkItemsAsMessages,
                    into: &messages
                )
                continue
            }

            if typeTag == "user.notified" {
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                if let projectedNotification = projectUserNotifiedEntry(
                    entry,
                    index: index,
                    runID: runID,
                    createdAt: entryCreatedAt,
                    updatedAt: entryUpdatedAt,
                    completedAssistantTextsByRun: completedAssistantTextsByRun
                ) {
                    messages.append(projectedNotification)
                }
                continue
            }

            if typeTag == "request.opened" || typeTag == "request_opened" {
                if let approval = parseInlineApproval(entry, typeTag: typeTag) {
                    attachInlineApproval(approval, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                if let ask = parseAskRequest(entry, typeTag: typeTag) {
                    attachAskRequest(ask, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                if let secret = parseSecretRequestCard(entry, typeTag: typeTag) {
                    attachSecretRequest(secret, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                if let handoff = parseHumanHandoffCard(entry, typeTag: typeTag) {
                    attachHumanHandoff(handoff, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                continue
            }

            let isInputType = (typeTag == "input.accepted" || typeTag == "user_message" || typeTag == "user")
            let id: String
            if typeTag == "input.accepted" {
                id = (entry["inputId"] as? String)
                    ?? (entry["id"] as? String)
                    ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
            } else if typeTag == "user_message" {
                id = (entry["messageId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (entry["id"] as? String)
                    ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
            } else {
                id = (entry["id"] as? String)
                    ?? (entry["inputId"] as? String)
                    ?? (entry["itemId"] as? String)
                    ?? (entry["requestId"] as? String)
                    ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
            }
            let rawEntryID = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            let inherited = isInputType ? (inputAttributionByID[id] ?? rawEntryID.flatMap { inputAttributionByID[$0] }) : nil
            let resolvedInput = isInputType ? resolveInputAttribution(entry: entry, inherited: inherited) : nil
            guard let mappedRole = resolvedInput?.role ?? mapKnownMessageRole(typeTag: typeTag, entry: entry, inheritedAttribution: inherited) else {
                continue
            }
            let text = extractLineBody(entry)
            let role = mappedRole
            let author = (entry["author"] as? String)
                ?? (resolvedInput?.attribution == .automation
                    ? "Automation"
                    : (role == .user ? "You" : (role == .assistant ? "GOAT" : (role == .tool ? "Tool" : "System"))))

            let inlineApproval = parseInlineApproval(entry, typeTag: typeTag)
            let askRequest = parseAskRequest(entry, typeTag: typeTag)
            let attachments = decodeMessageAttachments(entry["attachments"])
            if text.isEmpty && attachments.isEmpty && inlineApproval == nil && askRequest == nil { continue }

            if let inlineApproval, text.isEmpty, attachments.isEmpty {
                attachInlineApproval(inlineApproval, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                continue
            }
            if let askRequest, text.isEmpty, attachments.isEmpty {
                attachAskRequest(askRequest, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                continue
            }

            messages.append(ThreadMessageItem(
                id: id, role: role, authorLabel: author, body: text, timestampLabel: "",
                isStreaming: (entry["streaming"] as? Bool) ?? (entry["isStreaming"] as? Bool) ?? false,
                createdAt: entryCreatedAt, updatedAt: entryUpdatedAt ?? entryCreatedAt,
                inlineApproval: inlineApproval, askRequest: askRequest,
                attachments: attachments,
                inlineAttachmentIDs: inlineAttachmentIDs(
                    text: text,
                    context: entry["context"],
                    contextRecords: entry["contextRecords"]
                ),
                inputAttribution: resolvedInput?.attribution,
                scheduledTaskId: resolvedInput?.scheduledTaskId
            ))
        }

        if let usageLimit = projectUsageLimitRecovery(from: ownSortedEntries) {
            attachUsageLimitRecovery(usageLimit, createdAt: nil, updatedAt: nil, into: &messages)
        }

        let hasOpenRun = activeRunID != nil
        if let activeMarkdownOverride, !activeMarkdownOverride.isEmpty, !(sawRunLifecycle && !hasOpenRun) {
            let trimmedOverride = activeMarkdownOverride.trimmingCharacters(in: .whitespacesAndNewlines)
            let coveredByCompletedAssistant = !trimmedOverride.isEmpty && messages.contains { msg in
                guard msg.role == .assistant, !msg.isStreaming else { return false }
                let bodyTrimmed = msg.body.trimmingCharacters(in: .whitespacesAndNewlines)
                return bodyTrimmed == trimmedOverride || bodyTrimmed.hasPrefix(trimmedOverride)
            }
            if let lastIdx = messages.lastIndex(where: { $0.role == .assistant && $0.isStreaming }) {
                messages[lastIdx] = messages[lastIdx].replacing(body: activeMarkdownOverride, isStreaming: true)
            } else if !coveredByCompletedAssistant, !trimmedOverride.isEmpty {
                messages.append(ThreadMessageItem(
                    id: "streaming-tail", role: .assistant, authorLabel: "GOAT",
                    body: activeMarkdownOverride, timestampLabel: "", isStreaming: true, localTime: .now
                ))
            }
        }

        return (messages, maxSeq, hasOpenRun, sawRunLifecycle)
    }

    // MARK: - Private Page Helpers

    private static let ignoredLogLineTypes: Set<String> = [
        "thread.created", "thread.changed", "run.started", "run.accepted", "run.finished",
        "input.delivered", "input.changed", "input.steering", "input.steer_read",
        "input.cancelled", "input.dropped",
        "checkpoint", "goal.updated", "provider.switched", "session.cleared",
        "branch.switched", "child.started", "child.reported",
    ]

    /// Mirrors RN `threadProjection.ts:1243-1249, 1546-1557`:
    /// `input.accepted` is suppressed whenever a matching `item.completed(user_message)` echoes it (`messageId`/`id`)
    /// or `input.cancelled`/`input.dropped` cancels it, while still rendering prompts for engines that never echo `user_message`.
    static func collectCoveredAndSuppressedInputIDs(
        from rawEntries: [[String: Any]]
    ) -> (coveredIDs: Set<String>, suppressedIDs: Set<String>) {
        var coveredIDs: Set<String> = []
        var suppressedIDs: Set<String> = []
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            let inputID = (entry["inputId"] as? String) ?? (entry["id"] as? String)
            if tag == "input.cancelled" || tag == "input.dropped"
                || (tag == "input.changed" && (entry["cancelled"] as? Bool) == true)
                || (tag == "input.delivered" && ((entry["outcome"] as? String)?.lowercased() == "refused")) {
                if let inputID, !inputID.isEmpty {
                    suppressedIDs.insert(inputID)
                }
            } else if tag == "item.completed", let nested = entry["item"] as? [String: Any],
                      ((nested["type"] as? String) ?? "").lowercased() == "user_message" {
                if let msgID = nested["messageId"] as? String, !msgID.isEmpty { coveredIDs.insert(msgID) }
                if let id = nested["id"] as? String, !id.isEmpty { coveredIDs.insert(id) }
            } else if tag == "user_message" {
                if let msgID = entry["messageId"] as? String, !msgID.isEmpty { coveredIDs.insert(msgID) }
                if let id = entry["id"] as? String, !id.isEmpty { coveredIDs.insert(id) }
            }
        }
        return (coveredIDs, suppressedIDs)
    }

    static func projectCompletedTurnItem(
        _ item: [String: Any], seq: UInt64?, index: Int, runID: String?,
        finishedRunIDs: Set<String>,
        inputAttributionByID: [String: InputAttribution],
        inputAttachmentsByID: [String: [ThreadMessageAttachment]],
        contextRecordsByInputID: [String: [[String: Any]]],
        createdAt: Date?, updatedAt: Date?,
        hostRequestIDByScopedItem: [String: String], hostRequestIDByRunlessItem: [String: String],
        includeWorkItemsAsMessages: Bool, into messages: inout [ThreadMessageItem]
    ) {
        let id = (item["id"] as? String) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"
        func resolveHostRequestID() -> String {
            if let mapped = hostRequestIDByScopedItem["\(runID ?? "")\u{0000}\(id)"] { return mapped }
            if runID == nil, let mapped = hostRequestIDByRunlessItem[id] { return mapped }
            return (item["requestId"] as? String) ?? id
        }
        let bodyType = ((item["type"] as? String) ?? "").lowercased()
        switch bodyType {
        case "user_message":
            let text = (item["text"] as? String) ?? ""
            let userMsgID = (item["messageId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? id
            let decodedAttachments = decodeMessageAttachments(item["attachments"])
            let attachments = decodedAttachments.isEmpty
                ? (inputAttachmentsByID[userMsgID] ?? inputAttachmentsByID[id] ?? [])
                : decodedAttachments
            guard !text.isEmpty || !attachments.isEmpty else { return }
            let inherited = inputAttributionByID[userMsgID] ?? inputAttributionByID[id]
            let resolved = resolveInputAttribution(entry: item, inherited: inherited)
            let role = resolved.role
            let authorLabel = resolved.attribution == .automation ? "Automation" : (role == .user ? "You" : "System")
            messages.append(ThreadMessageItem(
                id: userMsgID, role: role, authorLabel: authorLabel, body: text, timestampLabel: "",
                isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                attachments: attachments,
                inlineAttachmentIDs: inlineAttachmentIDs(
                    text: text,
                    context: item["context"],
                    contextRecords: item["contextRecords"] ?? contextRecordsByInputID[userMsgID] ?? contextRecordsByInputID[id]
                ),
                inputAttribution: resolved.attribution,
                scheduledTaskId: resolved.scheduledTaskId
            ))

        case "assistant_message":
            let text = (item["text"] as? String) ?? ""
            let attachments = decodeMessageAttachments(item["attachments"])
            guard !text.isEmpty || !attachments.isEmpty else { return }
            let isRunFinished = runID.map { finishedRunIDs.contains($0) } ?? false
            let effectiveStreaming = isRunFinished ? false : ((item["streaming"] as? Bool) ?? false)
            messages.append(ThreadMessageItem(
                id: id, role: .assistant, authorLabel: "GOAT", body: text, timestampLabel: "",
                isStreaming: effectiveStreaming,
                createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                attachments: attachments,
                inlineAttachmentIDs: inlineAttachmentIDs(
                    text: text,
                    context: item["context"],
                    contextRecords: item["contextRecords"]
                )
            ))

        case "proposed_plan":
            let md = (item["markdown"] as? String) ?? ""
            guard !md.isEmpty else { return }
            let plan = ThreadProposedPlanCard(planID: id, markdown: md, status: .pending)
            messages.append(ThreadMessageItem(
                id: id, role: .assistant, authorLabel: "Plan", body: md, timestampLabel: "",
                isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                proposedPlan: plan
            ))

        case "secret_request":
            if let card = parseSecretRequestCard(item, typeTag: bodyType, resolvedRequestID: resolveHostRequestID()) {
                attachSecretRequest(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)
            }

        case "human_handoff":
            if let card = parseHumanHandoffCard(item, typeTag: bodyType, resolvedRequestID: resolveHostRequestID()) {
                attachHumanHandoff(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)
            }

        case "command_execution":
            // L9-04: when `feed` is populated, command executions live only in `feed` work rows.
            guard includeWorkItemsAsMessages else { return }
            let cmd = (item["input"] as? String) ?? ""
            let out = (item["output"] as? String) ?? ""
            messages.append(ThreadMessageItem(
                id: id, role: .tool, authorLabel: "Command", body: out.isEmpty ? cmd : "\(cmd)\n\(out)",
                timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt
            ))

        case "approval_request":
            // `codex-hooks` is a non-approvable notice (`turn_item/types.rs:210-214`, `P1-07`).
            let rawReqKind = ((item["requestKind"] as? String) ?? "").lowercased()
            guard rawReqKind != "codex-hooks" && rawReqKind != "codex_hooks" else { return }
            // L9-04 / L9-09: attach onto an existing message so `ThreadPendingRequestsView` renders one card
            // above the composer without `ThreadFeedSourceResolver.merge` appending a duplicate plain bubble.
            let reqID = resolveHostRequestID()
            let prompt = (item["prompt"] as? String) ?? (item["reason"] as? String) ?? "Approval required"
            let title = approvalTitle(for: item["requestKind"] as? String, fallback: item["title"] as? String)
            let card = ThreadInlineApprovalCard(
                decisionID: reqID,
                title: title,
                summary: prompt,
                requiresBiometricApproval: false,
                resolutionLabel: nil
            )
            attachInlineApproval(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)

        case "user_input_request":
            let reqID = resolveHostRequestID()
            let questions = parseUserInputQuestions(item["questions"] as? [[String: Any]])
            let card: ThreadAskRequestCard
            if !questions.isEmpty {
                card = ThreadAskRequestCard(
                    decisionID: reqID,
                    questions: questions,
                    dismissible: (item["dismissible"] as? Bool) ?? true,
                    canRespond: (item["canRespond"] as? Bool) ?? true,
                    answeredText: nil
                )
            } else {
                let q0 = (item["questions"] as? [[String: Any]])?.first
                let question = (q0?["question"] as? String) ?? "Input requested"
                let opts = ((q0?["options"] as? [[String: Any]]) ?? []).compactMap { ($0["label"] as? String) ?? ($0["value"] as? String) }
                card = ThreadAskRequestCard(decisionID: reqID, question: question, options: opts, allowCustomAnswer: true, answeredText: nil)
            }
            attachAskRequest(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)

        default:
            break
        }
    }

    static func attachInlineApproval(
        _ card: ThreadInlineApprovalCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.inlineApproval?.decisionID == card.decisionID }) {
            let existing = messages[idx].inlineApproval
            let merged = ThreadInlineApprovalCard(
                decisionID: card.decisionID,
                title: (existing?.title == "Approval required" && card.title != "Approval required")
                    ? card.title : (existing?.title ?? card.title),
                summary: (existing?.summary.count ?? 0) >= card.summary.count ? (existing?.summary ?? card.summary) : card.summary,
                requiresBiometricApproval: false,
                resolutionLabel: card.resolutionLabel ?? existing?.resolutionLabel
            )
            messages[idx] = messages[idx].replacing(inlineApproval: merged)
            return
        }
        // Attach onto the latest real message with an open `inlineApproval` slot so no synthetic bubble is added.
        if let idx = messages.lastIndex(where: { $0.inlineApproval == nil }) {
            messages[idx] = messages[idx].replacing(inlineApproval: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-approval-\(card.decisionID)",
            role: .assistant, authorLabel: "Approval", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            inlineApproval: card
        ))
    }

    static func attachAskRequest(
        _ card: ThreadAskRequestCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.askRequest?.decisionID == card.decisionID }) {
            let existing = messages[idx].askRequest
            let preferIncoming = Self.isRicherAskCard(incoming: card, existing: existing)
            if preferIncoming || (existing?.answeredText == nil && card.answeredText != nil) {
                let merged = ThreadAskRequestCard(
                    decisionID: card.decisionID,
                    questions: preferIncoming ? card.questions : (existing?.questions ?? card.questions),
                    dismissible: preferIncoming ? card.dismissible : (existing?.dismissible ?? card.dismissible),
                    canRespond: preferIncoming ? card.canRespond : (existing?.canRespond ?? card.canRespond),
                    answeredText: card.answeredText ?? existing?.answeredText
                )
                messages[idx] = messages[idx].replacing(askRequest: merged)
            }
            return
        }
        if let idx = messages.lastIndex(where: { $0.askRequest == nil }) {
            messages[idx] = messages[idx].replacing(askRequest: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-ask-\(card.decisionID)",
            role: .assistant, authorLabel: "Question", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            askRequest: card
        ))
    }

    static func applyRequestResolution(
        _ entry: [String: Any],
        into messages: inout [ThreadMessageItem]
    ) {
        guard let reqID = (entry["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !reqID.isEmpty else { return }
        let outcome = ((entry["outcome"] as? String) ?? "").lowercased()
        let resolutionLabel: String = switch outcome {
        case "accept", "acceptforsession", "acceptalways", "approved": "Approved"
        case "decline", "denied": "Denied"
        case "cancel", "cancelled", "withdrawn", "expired": "Cancelled"
        case "answered", "decided": (entry["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "Answered"
        default: outcome.isEmpty ? "Resolved" : outcome.capitalized
        }

        for idx in messages.indices {
            let msg = messages[idx]
            if let appr = msg.inlineApproval, appr.decisionID == reqID {
                let updated = ThreadInlineApprovalCard(
                    decisionID: appr.decisionID,
                    title: appr.title,
                    summary: appr.summary,
                    requiresBiometricApproval: false,
                    resolutionLabel: resolutionLabel
                )
                messages[idx] = msg.replacing(inlineApproval: updated)
            }
            // L9-06 + Round-3 E2E #3: settle `askRequest` with the formatted answered summary so the
            // pending question card collapses cleanly and exposes the chosen answer.
            if let ask = msg.askRequest, ask.decisionID == reqID {
                let answeredSummary = formatResolvedQuestionSummary(entry: entry, ask: ask, outcome: outcome)
                messages[idx] = messages[idx].replacing(askRequest: ask.answered(answeredSummary))
            }
        }
        applyParityCardResolution(requestID: reqID, outcome: outcome, into: &messages)
    }

}

private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
