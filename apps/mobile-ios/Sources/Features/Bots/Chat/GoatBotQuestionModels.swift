import Foundation

/// Distinguishes a multi-question `question` (`user_input_request`) from a durable `decision` request.
public enum GoatBotQuestionKind: String, Sendable, Equatable, Hashable {
    case question
    case decision
}

/// A structured pending question card projected from the bot chat's thread log
/// (`request.opened` `kind == "question" | "decision"`, `checkpoint.fold.openRequests`,
/// or `item.completed` `type == "user_input_request"`).
public struct GoatBotQuestionRequest: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { requestID }
    public let requestID: String
    public let kind: GoatBotQuestionKind
    public let title: String?
    public let questions: [ThreadUserInputQuestion]
    public let dismissible: Bool
    public let canRespond: Bool
    public let canOperate: Bool

    public init(
        requestID: String,
        kind: GoatBotQuestionKind = .question,
        title: String? = nil,
        questions: [ThreadUserInputQuestion],
        dismissible: Bool = true,
        canRespond: Bool = true,
        canOperate: Bool = true
    ) {
        self.requestID = requestID
        self.kind = kind
        self.title = title
        self.questions = questions
        self.dismissible = dismissible
        self.canRespond = canRespond
        self.canOperate = canOperate
    }

    public var allowsSubmission: Bool { canRespond && canOperate }
}

/// Letter badges (`A`, `B`, `C`, ...) matching RN `goatBotChoiceLetter` (`GoatBotMessageParts.tsx`).
public enum GoatBotQuestionChoiceLetter {
    public static func letter(for index: Int) -> String {
        guard index >= 0 else { return "?" }
        let alphabet = Array("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        if index < alphabet.count {
            return String(alphabet[index])
        }
        let first = alphabet[(index / alphabet.count) % alphabet.count]
        let second = (index % alphabet.count) + 1
        return "\(first)\(second)"
    }
}

/// The fixed English here is the source text of the localized question card copy in `BotL10n`, so it stays English.
public enum GoatBotQuestionCopy {
    public static let badgeQuestion = "Question"
    public static let badgeDecision = "Decision needed"
    public static let somethingElse = "Something else"
    public static let somethingElseHint = "Type your own answer"
    public static let customAnswerPlaceholder = "Type your own answer…"
    public static let submitSingle = "Submit answer"
    public static let submitMultiple = "Submit answers"
    public static let dismissWithoutAnswering = "Dismiss without answering"
    public static let cannotOperate = "This connection cannot answer questions."
    public static let notResumable =
        "The provider process for this request is no longer available. Interrupt or restart the run to continue."
    public static let closedTitle = "This request is no longer open"
    public static let closedDetail =
        "Another device may have answered it, or the agent closed it. Nothing more to do here."
    public static let waiting = "Sending answer…"
    public static var submitFailedFallback: String { BotL10n.chatQuestionSubmitFailed(GoatL10n.activeLocale) }
    public static var dismissFailedFallback: String { BotL10n.chatQuestionDismissFailed(GoatL10n.activeLocale) }
}

/// Parses structured pending question cards and inline choice arrays from `HostFrame::Page` entries.
enum GoatBotQuestionProjection {
    static func parsePendingQuestion(
        _ entry: [String: Any],
        isCheckpoint: Bool,
        canOperate: Bool
    ) -> GoatBotQuestionRequest? {
        let rawKind = ((entry["kind"] as? String) ?? (entry["requestKind"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let itemObj = entry["item"] as? [String: Any]
        let itemType = ((itemObj?["type"] as? String) ?? "").lowercased()
        let isQuestionKind = rawKind == "question" || rawKind == "user_input" || rawKind == "user_input_request"
        let isDecisionKind = rawKind == "decision"
        let isItemQuestion = itemType == "user_input_request"
        guard isQuestionKind || isDecisionKind || isItemQuestion else {
            return nil
        }

        let requestID = nonEmpty(entry["requestId"])
            ?? nonEmpty(entry["id"])
            ?? nonEmpty(itemObj?["requestId"])
            ?? nonEmpty(itemObj?["id"])
        guard let requestID else { return nil }

        let kind: GoatBotQuestionKind = isDecisionKind ? .decision : .question
        let rawCapability = ((entry["responseCapability"] as? String)
            ?? (itemObj?["responseCapability"] as? String)
            ?? "live")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let responseResumable = rawCapability != "not_resumable" && rawCapability != "notresumable"
        let explicitCanRespond = (entry["canRespond"] as? Bool) ?? (itemObj?["canRespond"] as? Bool) ?? true
        let canRespond = responseResumable && explicitCanRespond
        let dismissible = (entry["dismissible"] as? Bool)
            ?? (itemObj?["dismissible"] as? Bool)
            ?? (kind == .question)

        let rawQuestions = (itemObj?["questions"] as? [[String: Any]])
            ?? (entry["questions"] as? [[String: Any]])
            ?? ((entry["pending"] as? [String: Any])?["questions"] as? [[String: Any]])
            ?? ((entry["question"] as? [String: Any])?["questions"] as? [[String: Any]])
            ?? (entry["restartQuestions"] as? [[String: Any]])

        let parsedQuestions = parseQuestionsArray(rawQuestions)
        let title = nonEmpty(entry["title"])
            ?? nonEmpty(entry["summary"])
            ?? nonEmpty(itemObj?["title"])

        if !parsedQuestions.isEmpty {
            return GoatBotQuestionRequest(
                requestID: requestID,
                kind: kind,
                title: title,
                questions: parsedQuestions,
                dismissible: dismissible,
                canRespond: canRespond,
                canOperate: canOperate
            )
        }

        // Flat single-question / decision wire shape (e.g. `decision.request` or flat `request.opened`).
        let prompt = nonEmpty(entry["question"])
            ?? nonEmpty(entry["prompt"])
            ?? nonEmpty(itemObj?["question"])
            ?? nonEmpty(itemObj?["prompt"])
            ?? nonEmpty(entry["context"])
            ?? nonEmpty(entry["summary"])
            ?? title
            ?? (kind == .decision ? BotL10n.chatDecisionRequired(GoatL10n.activeLocale) : BotL10n.chatInputRequested(GoatL10n.activeLocale))

        let rawOptions = (entry["options"] as? [[String: Any]])
            ?? (itemObj?["options"] as? [[String: Any]])
            ?? ((entry["decision"] as? [String: Any])?["options"] as? [[String: Any]])
        let stringOptions = (entry["options"] as? [String])
            ?? (itemObj?["options"] as? [String])
            ?? []
        let options: [ThreadUserInputOption]
        if let rawOptions, !rawOptions.isEmpty {
            options = parseOptions(rawOptions)
        } else {
            options = stringOptions.compactMap { raw in
                let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? nil : ThreadUserInputOption(label: trimmed)
            }
        }

        let multiSelect = (entry["multiSelect"] as? Bool)
            ?? (entry["multi_select"] as? Bool)
            ?? (itemObj?["multiSelect"] as? Bool)
            ?? (itemObj?["multi_select"] as? Bool)
            ?? false
        let allowCustom = (entry["allowCustomAnswer"] as? Bool)
            ?? (entry["allow_custom_answer"] as? Bool)
            ?? (entry["allowOther"] as? Bool)
            ?? (entry["isOther"] as? Bool)
            ?? (itemObj?["allowCustomAnswer"] as? Bool)
            ?? (itemObj?["allow_custom_answer"] as? Bool)
            ?? true
        let required = (entry["required"] as? Bool) ?? true
        let initialAnswer = (entry["initialAnswer"] as? String) ?? (entry["initial_answer"] as? String)
        let questionID = kind == .decision ? "goat2:decision" : (nonEmpty(entry["questionId"]) ?? requestID)
        let header = (kind == .decision && title != nil && title != prompt) ? (title ?? "") : ""
        let single = ThreadUserInputQuestion(
            id: questionID,
            header: header,
            question: prompt,
            options: options,
            multiSelect: multiSelect,
            allowCustomAnswer: allowCustom,
            required: required,
            initialAnswer: initialAnswer
        )
        return GoatBotQuestionRequest(
            requestID: requestID,
            kind: kind,
            title: title,
            questions: [single],
            dismissible: isCheckpoint ? dismissible : dismissible,
            canRespond: canRespond,
            canOperate: canOperate
        )
    }

    static func parseCompletedUserInputItem(
        _ nested: [String: Any],
        entry: [String: Any],
        canOperate: Bool
    ) -> GoatBotQuestionRequest? {
        let reqID = nonEmpty(nested["requestId"])
            ?? nonEmpty(entry["requestId"])
            ?? nonEmpty(nested["id"])
            ?? nonEmpty(entry["id"])
        guard let reqID else { return nil }
        var synthetic = nested
        synthetic["requestId"] = reqID
        synthetic["kind"] = "question"
        if synthetic["responseCapability"] == nil, let cap = entry["responseCapability"] {
            synthetic["responseCapability"] = cap
        }
        return parsePendingQuestion(synthetic, isCheckpoint: false, canOperate: canOperate)
    }

    /// Parses inline choice options directly attached to a bot reply (`options` / `choices`).
    static func parseInlineOptions(from obj: [String: Any]) -> [String] {
        for key in ["options", "choices"] {
            if let list = obj[key] as? [String] {
                let cleaned = list.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
                if !cleaned.isEmpty { return cleaned }
            }
            if let list = obj[key] as? [[String: Any]] {
                let cleaned = list.compactMap { item in
                    nonEmpty(item["label"]) ?? nonEmpty(item["value"]) ?? nonEmpty(item["id"])
                }
                if !cleaned.isEmpty { return cleaned }
            }
        }
        return []
    }

    static func isRicher(incoming: GoatBotQuestionRequest, existing: GoatBotQuestionRequest?) -> Bool {
        guard let existing else { return true }
        if incoming.questions.count != existing.questions.count {
            return incoming.questions.count > existing.questions.count
        }
        let incomingOptions = incoming.questions.reduce(0) { $0 + $1.options.count }
        let existingOptions = existing.questions.reduce(0) { $0 + $1.options.count }
        if incomingOptions != existingOptions {
            return incomingOptions > existingOptions
        }
        let incomingHasMulti = incoming.questions.contains(where: \.multiSelect)
        let existingHasMulti = existing.questions.contains(where: \.multiSelect)
        if incomingHasMulti != existingHasMulti { return incomingHasMulti }
        let existingIsPlaceholder = existing.questions.count == 1
            && existing.questions[0].id == existing.requestID
            && existing.questions[0].options.isEmpty
        let incomingIsSpecific = incoming.questions.first.map {
            $0.id != incoming.requestID || !$0.options.isEmpty || !$0.header.isEmpty
        } ?? false
        return existingIsPlaceholder && incomingIsSpecific
    }

    private static func parseQuestionsArray(_ rawList: [[String: Any]]?) -> [ThreadUserInputQuestion] {
        guard let rawList, !rawList.isEmpty else { return [] }
        return rawList.enumerated().compactMap { index, qObj in
            let qID = nonEmpty(qObj["id"]) ?? "q-\(index)"
            guard let prompt = nonEmpty(qObj["question"]) ?? nonEmpty(qObj["prompt"]) else {
                return nil
            }
            let header = nonEmpty(qObj["header"]) ?? ""
            let options: [ThreadUserInputOption]
            if let rawOpts = qObj["options"] as? [[String: Any]] {
                options = parseOptions(rawOpts)
            } else if let strOpts = qObj["options"] as? [String] {
                options = strOpts.compactMap { raw in
                    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                    return trimmed.isEmpty ? nil : ThreadUserInputOption(label: trimmed)
                }
            } else {
                options = []
            }
            let multiSelect = (qObj["multiSelect"] as? Bool) ?? (qObj["multi_select"] as? Bool) ?? false
            let allowCustom = (qObj["allowCustomAnswer"] as? Bool)
                ?? (qObj["allow_custom_answer"] as? Bool)
                ?? (qObj["allowOther"] as? Bool)
                ?? (qObj["isOther"] as? Bool)
                ?? true
            let required = (qObj["required"] as? Bool) ?? true
            let initialAnswer = (qObj["initialAnswer"] as? String) ?? (qObj["initial_answer"] as? String)
            return ThreadUserInputQuestion(
                id: qID,
                header: header,
                question: prompt,
                options: options,
                multiSelect: multiSelect,
                allowCustomAnswer: allowCustom,
                required: required,
                initialAnswer: initialAnswer
            )
        }
    }

    private static func parseOptions(_ rawOptions: [[String: Any]]) -> [ThreadUserInputOption] {
        rawOptions.compactMap { opt in
            guard let label = nonEmpty(opt["label"]) ?? nonEmpty(opt["value"]) ?? nonEmpty(opt["id"]) else {
                return nil
            }
            let value = nonEmpty(opt["value"]) ?? nonEmpty(opt["id"])
            let description = nonEmpty(opt["description"])
            return ThreadUserInputOption(label: label, value: value, description: description)
        }
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
