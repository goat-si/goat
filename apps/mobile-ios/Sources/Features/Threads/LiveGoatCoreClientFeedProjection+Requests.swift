import Foundation

/// Request lifecycle (`request.opened` + `request.resolved`) projection helpers for `LiveGoatCoreClientFeedProjection`.
/// Projects settled questions (`user_input_request`) into standalone answered summary rows and settled approvals
/// (`approval_request`) into visible outcome rows, while routing dedicated interactive card kinds (`usage_limit`,
/// `secret`, `handoff`) to their first-class Thread Detail cards (`ThreadPageProjection+ParityCards`) so they
/// never leak into approval work-log rows.
extension LiveGoatCoreClientFeedProjection {
    /// Request kinds handled by dedicated Thread Detail interactive cards (`SecretRequestCard`,
    /// `HumanHandoffCard`, `UsageLimitRecoveryCard`, `ThreadDetailResendCardView`) rather than approval work-log rows.
    private static let dedicatedCardRequestKinds: Set<String> = ["usage_limit", "secret", "handoff", "resend"]

    struct OpenedRequestMeta {
        let requestID: String
        let runID: String?
        let itemID: String?
        let kind: String
        let summary: String
        let context: String?
        let openedAt: Date?
        let rawItem: [String: Any]?
        let rawEntry: [String: Any]
    }

    struct ResolvedRequestMeta {
        let requestID: String
        let outcome: String
        let resolvedAt: Date?
        let rawEntry: [String: Any]
    }

    struct RequestLookup {
        let openedByID: [String: OpenedRequestMeta]
        let resolvedByID: [String: ResolvedRequestMeta]
        let completedItemByRequestID: [String: [String: Any]]
        let requestIDByScopedItem: [String: String]
        let requestIDByRunlessItemID: [String: String]

        /// Resolves host `requestId` for a turn item without ever misbinding reused item IDs across runs
        /// (mirrors RN `threadProjection.ts:1404-1421`).
        func requestID(for item: [String: Any], itemID: String, runID: String?) -> String {
            let scopedKey = "\(runID ?? "")\u{0000}\(itemID)"
            if let mapped = requestIDByScopedItem[scopedKey] { return mapped }
            if runID == nil, let mapped = requestIDByRunlessItemID[itemID] { return mapped }
            if let explicit = (item["requestId"] as? String)?.feedTrimmedNonEmpty { return explicit }
            return itemID
        }
    }

    struct QuestionOptionSpec {
        let id: String?
        let value: String?
        let label: String
    }

    struct QuestionSpec {
        let id: String
        let question: String
        let options: [QuestionOptionSpec]
    }

    static func buildRequestLookup(from rawEntries: [[String: Any]]) -> RequestLookup {
        var openedByID: [String: OpenedRequestMeta] = [:]
        var resolvedByID: [String: ResolvedRequestMeta] = [:]
        var requestIDByScopedItem: [String: String] = [:]
        var requestIDByRunlessItemID: [String: String] = [:]

        func recordOpenedRequest(_ entry: [String: Any]) {
            guard let reqID = (entry["requestId"] as? String)?.feedTrimmedNonEmpty else { return }
            let kind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let runID = (entry["runId"] as? String)?.feedTrimmedNonEmpty
            let rawItem = entry["item"] as? [String: Any]
            let itemID = (entry["itemId"] as? String)?.feedTrimmedNonEmpty
                ?? (rawItem?["id"] as? String)?.feedTrimmedNonEmpty
            let summary = (entry["summary"] as? String)?.feedTrimmedNonEmpty
                ?? (entry["title"] as? String)?.feedTrimmedNonEmpty
                ?? ((entry["approval"] as? [String: Any])?["prompt"] as? String)?.feedTrimmedNonEmpty
                ?? ""
            let context = (entry["context"] as? String)?.feedTrimmedNonEmpty
                ?? ((entry["approval"] as? [String: Any])?["reason"] as? String)?.feedTrimmedNonEmpty
            let openedAt = LiveGoatCoreClientProjections.parseSingleDate(
                entry,
                keys: ["openedAt", "at", "createdAt", "createdAtMs", "created_at_ms"]
            )
            // Always record every opened kind (including `usage_limit`, `secret`, `handoff`, `resend`) so later
            // `request.resolved` lines recognize and suppress them instead of falling into approval fallback.
            openedByID[reqID] = OpenedRequestMeta(
                requestID: reqID,
                runID: runID,
                itemID: itemID,
                kind: kind,
                summary: summary,
                context: context,
                openedAt: openedAt,
                rawItem: rawItem,
                rawEntry: entry
            )
            if let itemID {
                requestIDByScopedItem["\(runID ?? "")\u{0000}\(itemID)"] = reqID
                if runID == nil {
                    requestIDByRunlessItemID[itemID] = reqID
                }
            }
        }

        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "checkpoint", let fold = entry["fold"] as? [String: Any],
               let openReqs = fold["openRequests"] as? [[String: Any]] {
                for req in openReqs {
                    recordOpenedRequest(req)
                }
            } else if tag == "request.opened" || tag == "request_opened" {
                recordOpenedRequest(entry)
            } else if tag == "request.resolved" || tag == "request_resolved" {
                guard let reqID = (entry["requestId"] as? String)?.feedTrimmedNonEmpty else { continue }
                let outcome = ((entry["outcome"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                let resolvedAt = LiveGoatCoreClientProjections.parseSingleDate(
                    entry,
                    keys: ["resolvedAt", "at", "updatedAt", "createdAt", "updatedAtMs", "createdAtMs"]
                )
                resolvedByID[reqID] = ResolvedRequestMeta(
                    requestID: reqID,
                    outcome: outcome,
                    resolvedAt: resolvedAt,
                    rawEntry: entry
                )
            }
        }

        // Second pass: index completed `user_input_request` / `approval_request` turn items by resolved host
        // `requestId` so `request.resolved` arriving BEFORE `item.completed` still has full questions/options/prompt.
        var completedItemByRequestID: [String: [String: Any]] = [:]
        var activeRunID: String?
        let partialLookup = RequestLookup(
            openedByID: openedByID,
            resolvedByID: resolvedByID,
            completedItemByRequestID: [:],
            requestIDByScopedItem: requestIDByScopedItem,
            requestIDByRunlessItemID: requestIDByRunlessItemID
        )
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "run.started", let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty {
                activeRunID = rid
            } else if tag == "run.finished", activeRunID == (entry["runId"] as? String) {
                activeRunID = nil
            } else if tag == "item.completed", let nested = entry["item"] as? [String: Any] {
                let bodyType = ((nested["type"] as? String) ?? "").lowercased()
                guard bodyType == "user_input_request" || bodyType == "approval_request" else { continue }
                guard let itemID = (nested["id"] as? String)?.feedTrimmedNonEmpty else { continue }
                let runID = (entry["runId"] as? String)?.feedTrimmedNonEmpty ?? activeRunID
                let reqID = partialLookup.requestID(for: nested, itemID: itemID, runID: runID)
                completedItemByRequestID[reqID] = nested
            }
        }

        return RequestLookup(
            openedByID: openedByID,
            resolvedByID: resolvedByID,
            completedItemByRequestID: completedItemByRequestID,
            requestIDByScopedItem: requestIDByScopedItem,
            requestIDByRunlessItemID: requestIDByRunlessItemID
        )
    }

    static func appendResolvedRequestFallback(
        _ entry: [String: Any],
        fallbackDate: Date,
        runID: String?,
        requestLookup: RequestLookup,
        seenEntryIDs: inout Set<String>,
        entries: inout [ThreadFeedSourceEntry]
    ) {
        guard let reqID = (entry["requestId"] as? String)?.feedTrimmedNonEmpty else { return }
        let opened = requestLookup.openedByID[reqID]
        if let kind = opened?.kind, dedicatedCardRequestKinds.contains(kind) { return }
        let rawOutcome = ((entry["outcome"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if reqID.hasPrefix("resend:") || reqID.hasPrefix("usage_limit:") || rawOutcome == "resend" || rawOutcome == "dropped" {
            return
        }
        let resolved = requestLookup.resolvedByID[reqID] ?? ResolvedRequestMeta(
            requestID: reqID,
            outcome: rawOutcome,
            resolvedAt: LiveGoatCoreClientProjections.parseDates(entry).createdAt,
            rawEntry: entry
        )
        let richItem = requestLookup.completedItemByRequestID[reqID] ?? opened?.rawItem
        let effectiveRunID = opened?.runID ?? runID
        let effectiveDate = resolved.resolvedAt ?? opened?.openedAt ?? fallbackDate
        if isQuestionRequest(kind: opened?.kind, item: richItem, resolved: resolved) {
            let actID = "activity-question-\(reqID)"
            guard let activity = buildResolvedQuestionActivity(
                activityID: actID,
                createdAt: effectiveDate,
                runID: effectiveRunID,
                item: richItem,
                opened: opened,
                resolved: resolved
            ), seenEntryIDs.insert(actID).inserted else { return }
            entries.append(.activity(activity))
        } else {
            let actID = "activity-approval-\(reqID)"
            let hostTitle = (richItem?["title"] as? String)?.feedTrimmedNonEmpty ?? ""
            guard let activity = buildResolvedApprovalActivity(
                activityID: actID,
                createdAt: effectiveDate,
                runID: effectiveRunID,
                hostTitle: hostTitle,
                item: richItem,
                opened: opened,
                resolved: resolved
            ), seenEntryIDs.insert(actID).inserted else { return }
            entries.append(.activity(activity))
        }
    }

    static func isQuestionRequest(
        kind: String?,
        item: [String: Any]?,
        resolved: ResolvedRequestMeta?
    ) -> Bool {
        if ((item?["type"] as? String)?.lowercased()) == "user_input_request" { return true }
        if let kind {
            switch kind {
            case "question", "decision", "user_input", "user_input_request":
                return true
            default:
                break
            }
        }
        if let resolved {
            if let answers = resolved.rawEntry["answers"] as? [String: Any], !answers.isEmpty {
                return true
            }
            if resolved.outcome == "answered" || resolved.outcome == "decided" {
                return true
            }
        }
        return false
    }

    static func buildResolvedQuestionActivity(
        activityID: String,
        createdAt: Date,
        runID: String?,
        item: [String: Any]?,
        opened: OpenedRequestMeta?,
        resolved: ResolvedRequestMeta?
    ) -> ThreadFeedActivity? {
        if let kind = opened?.kind, dedicatedCardRequestKinds.contains(kind) { return nil }
        let inlineAnswerObj = item?["questionAnswer"] as? [String: Any]
        let itemStatus = ((item?["status"] as? String) ?? "").lowercased()
        let isItemSettled = ["completed", "cancelled", "canceled", "declined", "expired", "stopped"].contains(itemStatus)
        guard resolved != nil || inlineAnswerObj != nil || isItemSettled else {
            return nil
        }

        let outcome = resolved?.outcome.feedTrimmedNonEmpty ?? itemStatus
        let specs = extractQuestionSpecs(item: item, opened: opened)
        let hostTitle = (item?["title"] as? String)?.feedTrimmedNonEmpty
        let fallbackLabel = specs.first?.question.feedTrimmedNonEmpty
            ?? opened?.summary.feedTrimmedNonEmpty
            ?? hostTitle
            ?? ""

        if ["cancel", "cancelled", "canceled", "withdrawn", "expired", "dropped", "declined", "stopped"].contains(outcome) {
            let isDeclined = outcome == "declined"
            let detail = outcome == "expired" ? GoatL10n.sourceText("Expired")
                : isDeclined ? GoatL10n.sourceText("Declined") : GoatL10n.sourceText("Dismissed")
            return ThreadFeedActivity(
                id: activityID,
                createdAt: createdAt,
                runID: runID,
                kind: .userInputRequest,
                lifecycle: isDeclined ? .declined : .stopped,
                action: .other,
                label: fallbackLabel,
                detail: detail,
                indicatesFailure: isDeclined,
                questionAnswer: nil
            )
        }

        let answersMap = (resolved?.rawEntry["answers"] as? [String: Any])
            ?? (inlineAnswerObj?["answers"] as? [String: Any])
            ?? [:]
        let textFallback = (resolved?.rawEntry["text"] as? String)?.feedTrimmedNonEmpty
            ?? resolveOptionLabel(
                rawValue: (resolved?.rawEntry["optionId"] as? String)?.feedTrimmedNonEmpty,
                specs: specs
            )
            ?? (item?["answeredText"] as? String)?.feedTrimmedNonEmpty

        if specs.count == 1, let only = specs.first {
            let rawAnswer = answersMap[only.id] ?? (answersMap.count == 1 ? answersMap.values.first : nil)
            let formatted = formatAnswerValue(rawAnswer, options: only.options) ?? textFallback
            return ThreadFeedActivity(
                id: activityID,
                createdAt: createdAt,
                runID: runID,
                kind: .userInputRequest,
                lifecycle: .completed,
                action: .other,
                label: only.question.feedTrimmedNonEmpty ?? opened?.summary.feedTrimmedNonEmpty ?? hostTitle ?? "",
                detail: nil,
                questionAnswer: formatted ?? GoatL10n.sourceText("Answered")
            )
        }

        if specs.count > 1 {
            var pairs: [(question: String, answer: String)] = []
            for spec in specs {
                if let rawVal = answersMap[spec.id], let formatted = formatAnswerValue(rawVal, options: spec.options) {
                    pairs.append((spec.question, formatted))
                }
            }
            if !pairs.isEmpty {
                let compactSummary = pairs.map(\.answer).joined(separator: " · ")
                let expandedDetail = pairs.map { "\($0.question): \($0.answer)" }.joined(separator: "\n")
                return ThreadFeedActivity(
                    id: activityID,
                    createdAt: createdAt,
                    runID: runID,
                    kind: .userInputRequest,
                    lifecycle: .completed,
                    action: .other,
                    label: opened?.summary.feedTrimmedNonEmpty ?? specs.first?.question ?? "",
                    detail: expandedDetail,
                    questionAnswer: compactSummary
                )
            }
        }

        var fallbackAnswers: [String] = []
        for key in answersMap.keys.sorted() {
            if let formatted = formatAnswerValue(answersMap[key], options: []) {
                fallbackAnswers.append(formatted)
            }
        }
        let chosen = fallbackAnswers.isEmpty ? (textFallback ?? GoatL10n.sourceText("Answered")) : fallbackAnswers.joined(separator: " · ")
        return ThreadFeedActivity(
            id: activityID,
            createdAt: createdAt,
            runID: runID,
            kind: .userInputRequest,
            lifecycle: .completed,
            action: .other,
            label: fallbackLabel,
            detail: nil,
            questionAnswer: chosen
        )
    }

    static func buildResolvedApprovalActivity(
        activityID: String,
        createdAt: Date,
        runID: String?,
        hostTitle: String,
        item: [String: Any]?,
        opened: OpenedRequestMeta?,
        resolved: ResolvedRequestMeta?
    ) -> ThreadFeedActivity? {
        if let kind = opened?.kind, dedicatedCardRequestKinds.contains(kind) { return nil }
        if let itemKind = (item?["requestKind"] as? String)?.lowercased(), dedicatedCardRequestKinds.contains(itemKind) {
            return nil
        }
        let itemStatus = ((item?["status"] as? String) ?? "").lowercased()
        let isItemSettled = ["completed", "cancelled", "canceled", "declined", "expired", "stopped", "failed"].contains(itemStatus)
        guard resolved != nil || isItemSettled else {
            return nil
        }

        let outcome = resolved?.outcome.feedTrimmedNonEmpty ?? itemStatus
        let lifecycle: ThreadFeedLifecycle
        let outcomeLabel: GoatL10nSourceText
        let indicatesFailure: Bool
        switch outcome {
        case "accept", "approved", "completed":
            lifecycle = .completed
            outcomeLabel = "Approved"
            indicatesFailure = false
        case "acceptforsession":
            lifecycle = .completed
            outcomeLabel = "Approved for session"
            indicatesFailure = false
        case "acceptalways":
            lifecycle = .completed
            outcomeLabel = "Approved always"
            indicatesFailure = false
        case "decline", "declined", "denied":
            lifecycle = .declined
            outcomeLabel = "Declined"
            indicatesFailure = true
        case "expired":
            lifecycle = .stopped
            outcomeLabel = "Expired"
            indicatesFailure = false
        case "cancel", "cancelled", "canceled", "withdrawn", "dropped", "stopped":
            lifecycle = .stopped
            outcomeLabel = "Cancelled"
            indicatesFailure = false
        case "failed":
            lifecycle = .failed
            outcomeLabel = "Failed"
            indicatesFailure = true
        default:
            lifecycle = .completed
            outcomeLabel = outcome.isEmpty ? "Resolved" : GoatL10nSourceText(stringLiteral: outcome.capitalized)
            indicatesFailure = false
        }

        let label = hostTitle.feedTrimmedNonEmpty
            ?? opened?.summary.feedTrimmedNonEmpty
            ?? (item?["prompt"] as? String)?.feedTrimmedNonEmpty
            ?? ""
        let contextText = opened?.context?.feedTrimmedNonEmpty
            ?? (item?["reason"] as? String)?.feedTrimmedNonEmpty
            ?? (item?["prompt"] as? String)?.feedTrimmedNonEmpty
        let feedback = (resolved?.rawEntry["text"] as? String)?.feedTrimmedNonEmpty
        var detailParts: [String] = [GoatL10n.sourceText(outcomeLabel)]
        if let contextText, contextText != label {
            detailParts.append(contextText)
        }
        if let feedback, feedback != outcomeLabel.text {
            detailParts.append(feedback)
        }
        return ThreadFeedActivity(
            id: activityID,
            createdAt: createdAt,
            runID: runID,
            kind: .approvalRequest,
            lifecycle: lifecycle,
            action: .other,
            label: label,
            detail: detailParts.joined(separator: " — "),
            indicatesFailure: indicatesFailure
        )
    }

    private static func extractQuestionSpecs(
        item: [String: Any]?,
        opened: OpenedRequestMeta?
    ) -> [QuestionSpec] {
        let rawQuestions = (item?["questions"] as? [[String: Any]])
            ?? (opened?.rawItem?["questions"] as? [[String: Any]])
            ?? (opened?.rawEntry["restartQuestions"] as? [[String: Any]])
            ?? (opened?.rawEntry["questions"] as? [[String: Any]])
        if let rawQuestions, !rawQuestions.isEmpty {
            return rawQuestions.enumerated().compactMap { index, qObj in
                let qID = (qObj["id"] as? String)?.feedTrimmedNonEmpty ?? "q-\(index)"
                let qText = (qObj["question"] as? String)?.feedTrimmedNonEmpty
                    ?? (qObj["prompt"] as? String)?.feedTrimmedNonEmpty
                    ?? (qObj["header"] as? String)?.feedTrimmedNonEmpty
                    ?? ""
                guard !qText.isEmpty else { return nil }
                let options: [QuestionOptionSpec] = ((qObj["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                    let label = (opt["label"] as? String)?.feedTrimmedNonEmpty
                        ?? (opt["value"] as? String)?.feedTrimmedNonEmpty
                        ?? (opt["id"] as? String)?.feedTrimmedNonEmpty
                        ?? ""
                    guard !label.isEmpty else { return nil }
                    return QuestionOptionSpec(
                        id: (opt["id"] as? String)?.feedTrimmedNonEmpty,
                        value: (opt["value"] as? String)?.feedTrimmedNonEmpty,
                        label: label
                    )
                }
                return QuestionSpec(id: qID, question: qText, options: options)
            }
        }
        if let opened {
            let options: [QuestionOptionSpec] = ((opened.rawEntry["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let label = (opt["label"] as? String)?.feedTrimmedNonEmpty
                    ?? (opt["id"] as? String)?.feedTrimmedNonEmpty
                    ?? ""
                guard !label.isEmpty else { return nil }
                return QuestionOptionSpec(
                    id: (opt["id"] as? String)?.feedTrimmedNonEmpty,
                    value: (opt["value"] as? String)?.feedTrimmedNonEmpty ?? (opt["id"] as? String)?.feedTrimmedNonEmpty,
                    label: label
                )
            }
            let prompt = opened.summary.feedTrimmedNonEmpty ?? opened.context?.feedTrimmedNonEmpty
            if let prompt {
                return [QuestionSpec(id: "response", question: prompt, options: options)]
            }
        }
        return []
    }

    private static func resolveOptionLabel(rawValue: String?, specs: [QuestionSpec]) -> String? {
        guard let rawValue else { return nil }
        for spec in specs {
            if let match = spec.options.first(where: { $0.value == rawValue || $0.id == rawValue || $0.label == rawValue }) {
                return match.label
            }
        }
        return rawValue
    }

    private static func formatAnswerValue(_ raw: Any?, options: [QuestionOptionSpec]) -> String? {
        func displayLabel(for value: String) -> String {
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            if let match = options.first(where: { $0.value == trimmed || $0.id == trimmed || $0.label == trimmed }) {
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
}
