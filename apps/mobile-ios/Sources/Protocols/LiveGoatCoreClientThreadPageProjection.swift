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
        let rawEntries = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []

        var maxSeq: UInt64 = 0
        var hostRequestIDByScopedItem: [String: String] = [:]
        var hostRequestIDByRunlessItem: [String: String] = [:]
        for entry in rawEntries {
            let tag = (entry["type"] as? String ?? "").lowercased()
            if tag == "request.opened" || tag == "request_opened",
               let reqID = (entry["requestId"] as? String), !reqID.isEmpty,
               let itemID = (entry["itemId"] as? String), !itemID.isEmpty {
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                hostRequestIDByScopedItem["\(runID ?? "")\u{0000}\(itemID)"] = reqID
                if runID == nil { hostRequestIDByRunlessItem[itemID] = reqID }
            }
        }

        let (coveredInputIDs, suppressedInputIDs) = collectCoveredAndSuppressedInputIDs(from: rawEntries)

        var messages: [ThreadMessageItem] = []
        messages.reserveCapacity(rawEntries.count)
        var activeRunID: String?
        var sawRunLifecycle = false

        for (index, entry) in rawEntries.enumerated() {
            if let seq = uint64Value(entry["seq"]), seq > maxSeq { maxSeq = seq }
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
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? activeRunID
                projectCompletedTurnItem(
                    nested,
                    seq: uint64Value(entry["seq"]),
                    index: index,
                    runID: runID,
                    createdAt: parseDates(nested).createdAt ?? entryCreatedAt,
                    updatedAt: parseDates(nested).updatedAt ?? entryUpdatedAt,
                    hostRequestIDByScopedItem: hostRequestIDByScopedItem,
                    hostRequestIDByRunlessItem: hostRequestIDByRunlessItem,
                    includeWorkItemsAsMessages: includeWorkItemsAsMessages,
                    into: &messages
                )
                continue
            }

            if typeTag == "request.opened" || typeTag == "request_opened" {
                if let approval = parseInlineApproval(entry, typeTag: typeTag) {
                    attachInlineApproval(approval, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                if let ask = parseAskRequest(entry, typeTag: typeTag) {
                    attachAskRequest(ask, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                continue
            }

            let id = (entry["id"] as? String)
                ?? (entry["inputId"] as? String)
                ?? (entry["itemId"] as? String)
                ?? (entry["requestId"] as? String)
                ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                ?? "msg-\(index)"
            let text = extractLineBody(entry)
            let role = mapRole(typeTag: typeTag)
            let author = (entry["author"] as? String)
                ?? (role == .user ? "You" : (role == .assistant ? "GOAT" : (role == .tool ? "Tool" : "System")))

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
                attachments: attachments, inlineAttachmentIDs: inlineAttachmentIDs(text: text, context: entry["context"])
            ))
        }

        let hasOpenRun = activeRunID != nil
        if let activeMarkdownOverride, !activeMarkdownOverride.isEmpty, !(sawRunLifecycle && !hasOpenRun) {
            let trimmedOverride = activeMarkdownOverride.trimmingCharacters(in: .whitespacesAndNewlines)
            let lastAssistantMatches = messages.last(where: { $0.role == .assistant })?.body
                .trimmingCharacters(in: .whitespacesAndNewlines) == trimmedOverride
            if let lastIdx = messages.lastIndex(where: { $0.role == .assistant && $0.isStreaming }) {
                messages[lastIdx] = messages[lastIdx].replacing(body: activeMarkdownOverride, isStreaming: true)
            } else if !lastAssistantMatches {
                messages.append(ThreadMessageItem(
                    id: "streaming-tail", role: .assistant, authorLabel: "GOAT",
                    body: activeMarkdownOverride, timestampLabel: "", isStreaming: true, localTime: .now
                ))
            }
        }

        return (messages, maxSeq, hasOpenRun, sawRunLifecycle)
    }

    // RN collects context references in message text and intersects them with this message's records.
    static func inlineAttachmentIDs(text: String, context: Any?) -> Set<String> {
        guard let context = context as? [String: Any], let records = context["records"] as? [[String: Any]] else { return [] }
        let pattern = #"!?\[[^\[\]\n]{0,512}\]\((?:goat-context|t3-context)://v1/[a-z][a-z0-9-]{0,39}/([a-zA-Z0-9_-]{1,128})\)"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }
        let source = text as NSString
        var fences: [NSRange] = []
        var opening: (Character, Int, Int)?
        var offset = 0
        for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.drop { $0 == " " || $0 == "\t" || $0 == ">" }
            if let first = trimmed.first, first == "`" || first == "~" {
                let count = trimmed.prefix { $0 == first }.count
                if let start = opening {
                    if first == start.0, count >= start.1, trimmed.dropFirst(count).allSatisfy({ $0 == " " || $0 == "\t" }) {
                        fences.append(NSRange(location: start.2, length: offset + line.utf16.count - start.2))
                        opening = nil
                    }
                } else if count >= 3 { opening = (first, count, offset) }
            }
            offset += line.utf16.count + 1
        }
        let references = Set(regex.matches(in: text, range: NSRange(location: 0, length: source.length)).compactMap { match -> String? in
            guard !fences.contains(where: { NSIntersectionRange($0, match.range).length > 0 }) else { return nil }
            return source.substring(with: match.range(at: 1))
        })
        return Set(records.compactMap { record -> String? in
            guard let id = record["contextId"] as? String, references.contains(id) else { return nil }
            return record["attachmentId"] as? String
        })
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

    private static func projectCompletedTurnItem(
        _ item: [String: Any], seq: UInt64?, index: Int, runID: String?,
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
            let attachments = decodeMessageAttachments(item["attachments"])
            guard !text.isEmpty || !attachments.isEmpty else { return }
            let userMsgID = (item["messageId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? id
            messages.append(ThreadMessageItem(
                id: userMsgID, role: .user, authorLabel: "You", body: text, timestampLabel: "",
                isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                attachments: attachments, inlineAttachmentIDs: inlineAttachmentIDs(text: text, context: item["context"])
            ))

        case "assistant_message":
            let text = (item["text"] as? String) ?? ""
            let attachments = decodeMessageAttachments(item["attachments"])
            guard !text.isEmpty || !attachments.isEmpty else { return }
            messages.append(ThreadMessageItem(
                id: id, role: .assistant, authorLabel: "GOAT", body: text, timestampLabel: "",
                isStreaming: (item["streaming"] as? Bool) ?? false,
                createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                attachments: attachments, inlineAttachmentIDs: inlineAttachmentIDs(text: text, context: item["context"])
            ))

        case "proposed_plan":
            let md = (item["markdown"] as? String) ?? ""
            guard !md.isEmpty else { return }
            messages.append(ThreadMessageItem(
                id: id, role: .assistant, authorLabel: "Plan", body: md, timestampLabel: "",
                isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt
            ))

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

    private static func attachInlineApproval(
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

    private static func attachAskRequest(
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

    private static func applyRequestResolution(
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
    }

    static func formatResolvedQuestionSummary(
        entry: [String: Any],
        ask: ThreadAskRequestCard?,
        outcome: String
    ) -> String {
        if let answersMap = entry["answers"] as? [String: Any], !answersMap.isEmpty {
            var lines: [String] = []
            if let ask, !ask.questions.isEmpty {
                for q in ask.questions {
                    guard let rawVal = answersMap[q.id], let formatted = formatAnswerValue(rawVal, options: q.options) else {
                        continue
                    }
                    let prefix = q.question.trimmingCharacters(in: .whitespacesAndNewlines)
                    lines.append(prefix.isEmpty ? formatted : "\(prefix): \(formatted)")
                }
            }
            if lines.isEmpty {
                for key in answersMap.keys.sorted() {
                    if let formatted = formatAnswerValue(answersMap[key], options: []) {
                        lines.append("\(key): \(formatted)")
                    }
                }
            }
            if !lines.isEmpty {
                return lines.joined(separator: "\n")
            }
        }
        if let text = (entry["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
            return text
        }
        if let optionID = (entry["optionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !optionID.isEmpty {
            return optionID
        }
        switch outcome {
        case "cancel", "cancelled", "withdrawn", "expired": return "Dismissed"
        default: return "Answered"
        }
    }

    private static func formatAnswerValue(_ raw: Any?, options: [ThreadUserInputOption]) -> String? {
        func displayLabel(for value: String) -> String {
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            if let match = options.first(where: { $0.submitValue == trimmed || $0.label == trimmed }) {
                return match.label
            }
            return trimmed
        }
        if let str = raw as? String {
            let text = displayLabel(for: str)
            return text.isEmpty ? nil : text
        }
        if let arr = raw as? [String] {
            let joined = arr.map(displayLabel).filter { !$0.isEmpty }.joined(separator: ", ")
            return joined.isEmpty ? nil : joined
        }
        if let arr = raw as? [Any] {
            let strings = arr.compactMap { $0 as? String }.map(displayLabel).filter { !$0.isEmpty }
            return strings.isEmpty ? nil : strings.joined(separator: ", ")
        }
        if let obj = raw as? [String: Any], let nested = obj["answers"] {
            return formatAnswerValue(nested, options: options)
        }
        return nil
    }

    static func parseDates(_ entry: [String: Any]) -> (createdAt: Date?, updatedAt: Date?) {
        let created = parseSingleDate(entry, keys: ["createdAtMs", "created_at_ms", "at", "createdAt", "startedAt", "timestamp"])
        let updated = parseSingleDate(entry, keys: ["updatedAtMs", "updated_at_ms", "updatedAt", "completedAt"])
        return (created, updated ?? created)
    }

    static func parseSingleDate(_ entry: [String: Any], keys: [String]) -> Date? {
        for key in keys {
            if let ms = uint64Value(entry[key]), ms > 0 {
                return Date(timeIntervalSince1970: Double(ms) / 1000.0)
            }
            if let str = entry[key] as? String, let ms = LiveGoatCoreClientFrames.parseRFC3339Ms(str) {
                return Date(timeIntervalSince1970: Double(ms) / 1000.0)
            }
        }
        return nil
    }

    private static func approvalTitle(for rawKind: String?, fallback: String?) -> String {
        switch (rawKind ?? "").lowercased() {
        case "command", "exec", "shell", "command_execution": return "Run a command"
        case "file", "file_change", "edit": return "Edit files"
        case "network", "web": return "Network access"
        case "mcp", "tool", "dynamic_tool": return "Use a tool"
        default:
            return fallback?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "Approval required"
        }
    }

    private static func parseUserInputQuestions(_ rawList: [[String: Any]]?) -> [ThreadUserInputQuestion] {
        guard let rawList else { return [] }
        return rawList.enumerated().compactMap { index, qObj in
            let qID = (qObj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "q-\(index)"
            let qText = (qObj["question"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (qObj["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? ""
            guard !qText.isEmpty else { return nil }
            let header = (qObj["header"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let options: [ThreadUserInputOption] = ((qObj["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? ""
                guard !label.isEmpty else { return nil }
                let value = (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                let desc = (opt["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                return ThreadUserInputOption(label: label, value: value, description: desc)
            }
            return ThreadUserInputQuestion(
                id: qID,
                header: header,
                question: qText,
                options: options,
                multiSelect: (qObj["multiSelect"] as? Bool) ?? false,
                allowCustomAnswer: (qObj["allowsCustomAnswer"] as? Bool) ?? (qObj["allowCustomAnswer"] as? Bool) ?? true,
                required: (qObj["required"] as? Bool) ?? true
            )
        }
    }

    private static func mapRole(typeTag: String) -> ThreadMessageRole {
        if typeTag.contains("user") || typeTag.contains("input") { return .user }
        if typeTag.contains("tool") { return .tool }
        if typeTag.contains("system") || typeTag.contains("status") || typeTag.contains("error") { return .system }
        return .assistant
    }

    private static func extractLineBody(_ entry: [String: Any]) -> String {
        for key in ["text", "body", "content", "summary", "message"] {
            if let str = entry[key] as? String, !str.isEmpty { return str }
        }
        if let payload = entry["payload"] as? [String: Any] {
            for key in ["text", "summary", "prompt"] {
                if let str = payload[key] as? String, !str.isEmpty { return str }
            }
        }
        return ""
    }

    private static func parseInlineApproval(_ entry: [String: Any], typeTag: String) -> ThreadInlineApprovalCard? {
        let reqKind = (entry["kind"] as? String ?? "").lowercased()
        let isRequestApproval = (typeTag == "request.opened" || typeTag == "request_opened")
            && reqKind != "question" && reqKind != "decision" && reqKind != "usage_limit"
        guard typeTag.contains("approval") || typeTag.contains("permission") || isRequestApproval else {
            return nil
        }
        let requestID = (entry["requestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !requestID.isEmpty else { return nil }
        let approvalObj = entry["approval"] as? [String: Any]
        let approvalKind = (approvalObj?["kind"] as? String) ?? (entry["requestKind"] as? String) ?? reqKind
        let title = approvalTitle(for: approvalKind, fallback: entry["title"] as? String)
        let summary = (approvalObj?["prompt"] as? String)
            ?? (entry["context"] as? String)
            ?? extractLineBody(entry)
        return ThreadInlineApprovalCard(
            decisionID: requestID,
            title: title,
            summary: summary.isEmpty ? title : summary,
            requiresBiometricApproval: false,
            resolutionLabel: entry["resolution"] as? String
        )
    }

    private static func parseAskRequest(_ entry: [String: Any], typeTag: String) -> ThreadAskRequestCard? {
        let reqKind = (entry["kind"] as? String ?? "").lowercased()
        let isRequestAsk = (typeTag == "request.opened" || typeTag == "request_opened")
            && (reqKind == "question" || reqKind == "decision")
        guard typeTag.contains("question") || typeTag.contains("user_input") || typeTag.contains("decision") || isRequestAsk else {
            return nil
        }
        let requestID = (entry["requestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !requestID.isEmpty else { return nil }
        let rawQuestions = ((entry["item"] as? [String: Any])?["questions"] as? [[String: Any]])
            ?? (entry["restartQuestions"] as? [[String: Any]])
            ?? ((entry["pending"] as? [String: Any])?["questions"] as? [[String: Any]])
            ?? (entry["questions"] as? [[String: Any]])
        let structured = parseUserInputQuestions(rawQuestions)
        if !structured.isEmpty {
            return ThreadAskRequestCard(
                decisionID: requestID, questions: structured,
                dismissible: (entry["dismissible"] as? Bool) ?? true,
                canRespond: (entry["canRespond"] as? Bool) ?? true,
                answeredText: entry["answeredText"] as? String
            )
        }
        let question = (entry["question"] as? String) ?? extractLineBody(entry)
        let options: [String] = (entry["options"] as? [String])
            ?? (entry["options"] as? [[String: Any]])?.compactMap { opt in
                (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (opt["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            } ?? []
        return ThreadAskRequestCard(
            decisionID: requestID, question: question.isEmpty ? "Host requested input" : question,
            options: options, allowCustomAnswer: (entry["allowCustomAnswer"] as? Bool) ?? true,
            answeredText: entry["answeredText"] as? String
        )
    }

    private static func isRicherAskCard(incoming: ThreadAskRequestCard, existing: ThreadAskRequestCard?) -> Bool {
        guard let existing else { return true }
        if incoming.questions.count != existing.questions.count { return incoming.questions.count > existing.questions.count }
        let inOpts = incoming.questions.reduce(0) { $0 + $1.options.count }
        let exOpts = existing.questions.reduce(0) { $0 + $1.options.count }
        if inOpts != exOpts { return inOpts > exOpts }
        let exPlaceholder = existing.questions.count == 1 && existing.questions[0].id == existing.decisionID && existing.questions[0].options.isEmpty
        let inSpecific = incoming.questions.first.map { $0.id != incoming.decisionID || !$0.options.isEmpty || !$0.header.isEmpty } ?? false
        return exPlaceholder && inSpecific
    }
}

private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
