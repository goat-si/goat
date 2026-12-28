import Foundation

/// RN inbox payloads from `apps/mobile/src/features/workspace/InboxTabScreen.tsx` and the cards it renders.
/// Native has no decision-inbox feed yet, so these values are injected with the item.
public struct InboxEscalation: Sendable, Equatable, Hashable, Codable {
    public let by: String
    public let reason: String

    public init(by: String, reason: String) {
        self.by = by
        self.reason = reason
    }
}

/// RN `ProviderApprovalOption.decision` (`InboxTabScreen.tsx` localizedApprovalOptionLabel).
public enum InboxApprovalDecision: String, Sendable, Equatable, Hashable, Codable {
    case accept
    case acceptForSession
    case acceptAlways
    case decline
    case cancel
}

public struct InboxApprovalOption: Sendable, Equatable, Hashable, Codable {
    public let decision: InboxApprovalDecision
    public let label: String

    public init(decision: InboxApprovalDecision, label: String) {
        self.decision = decision
        self.label = label
    }
}

/// RN approval request body (`PendingApprovalCard` fields the inbox row reads).
public struct InboxApprovalRequest: Sendable, Equatable, Hashable, Codable {
    public let detail: String?
    public let reason: String?
    public let options: [InboxApprovalOption]
    public let isLive: Bool
    public let appName: String?
    public let externalSendWarning: String?
    /// Structured `human_approval/1` signed display fields when present on the request.
    public let humanApproval: HumanApprovalCardView?

    public static let defaultOptions: [InboxApprovalOption] = [
        InboxApprovalOption(decision: .accept, label: "Allow once"),
        InboxApprovalOption(decision: .acceptForSession, label: "Allow session"),
        InboxApprovalOption(decision: .decline, label: "Decline"),
    ]

    public init(
        detail: String? = nil,
        reason: String? = nil,
        options: [InboxApprovalOption] = InboxApprovalRequest.defaultOptions,
        isLive: Bool = true,
        appName: String? = nil,
        externalSendWarning: String? = nil,
        humanApproval: HumanApprovalCardView? = nil
    ) {
        self.detail = detail
        self.reason = reason
        self.options = options
        self.isLive = isLive
        self.appName = appName
        self.externalSendWarning = externalSendWarning
        self.humanApproval = humanApproval
    }
}

public struct InboxQuestionOption: Sendable, Equatable, Hashable, Codable {
    public let label: String
    public let description: String?
    /// What choosing this option sends; nil sends the trimmed label (RN `option.value ?? option.label.trim()`).
    public let value: String?

    public init(label: String, description: String? = nil, value: String? = nil) {
        self.label = label
        self.description = description
        self.value = value
    }

    /// The value sent for this option.
    public var answerValue: String { value ?? label.trimmingCharacters(in: .whitespacesAndNewlines) }
}

/// RN `PendingUserInput` question (`PendingUserInputBody`).
public struct InboxQuestion: Sendable, Equatable, Hashable, Codable, Identifiable {
    public let id: String
    public let header: String?
    public let question: String
    public let options: [InboxQuestionOption]
    public let multiSelect: Bool
    public let allowsCustomAnswer: Bool
    /// False lets the request go without this answer (RN question.required !== false).
    public let required: Bool

    public init(
        id: String,
        header: String? = nil,
        question: String,
        options: [InboxQuestionOption] = [],
        multiSelect: Bool = false,
        allowsCustomAnswer: Bool = false,
        required: Bool = true
    ) {
        self.id = id
        self.header = header
        self.question = question
        self.options = options
        self.multiSelect = multiSelect
        self.allowsCustomAnswer = allowsCustomAnswer
        self.required = required
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            id: try values.decode(String.self, forKey: .id),
            header: try values.decodeIfPresent(String.self, forKey: .header),
            question: try values.decode(String.self, forKey: .question),
            options: try values.decode([InboxQuestionOption].self, forKey: .options),
            multiSelect: try values.decode(Bool.self, forKey: .multiSelect),
            allowsCustomAnswer: try values.decode(Bool.self, forKey: .allowsCustomAnswer),
            // An item saved by an older app has no such field.
            required: try values.decodeIfPresent(Bool.self, forKey: .required) ?? true
        )
    }
}

public struct InboxDecisionOption: Sendable, Equatable, Hashable, Codable, Identifiable {
    public let id: String
    public let label: String
    public let consequence: String?

    public init(id: String, label: String, consequence: String? = nil) {
        self.id = id
        self.label = label
        self.consequence = consequence
    }
}

/// RN durable decision (`DecisionDurableCard.tsx`).
public struct InboxDurableDecision: Sendable, Equatable, Hashable, Codable {
    public let title: String
    public let context: String?
    public let options: [InboxDecisionOption]
    public let recommendedOptionID: String?

    public init(
        title: String,
        context: String? = nil,
        options: [InboxDecisionOption],
        recommendedOptionID: String? = nil
    ) {
        self.title = title
        self.context = context
        self.options = options
        self.recommendedOptionID = recommendedOptionID
    }
}

/// RN handoff target (`HumanHandoffCard` desktop / browser / other).
public enum InboxHandoffTarget: String, Sendable, Equatable, Hashable, Codable {
    case desktop
    case browser
    case other
}

public struct InboxHandoffRequest: Sendable, Equatable, Hashable, Codable {
    public let title: String
    public let reason: String
    public let target: InboxHandoffTarget
    public let kindLabel: String
    public let stateLabel: String
    public let canCancel: Bool
    /// Where the person finishes the step (`RequestHandoff.location`, e.g. "The agent's browser tab").
    public let location: String?

    public init(
        title: String,
        reason: String,
        target: InboxHandoffTarget,
        kindLabel: String,
        stateLabel: String,
        canCancel: Bool,
        location: String? = nil
    ) {
        self.title = title
        self.reason = reason
        self.target = target
        self.kindLabel = kindLabel
        self.stateLabel = stateLabel
        self.canCancel = canCancel
        self.location = location
    }
}

/// RN `HandoffHuman` (`HumanHandoffCard.tsx:354-404`): instructions shown after `Review request`
/// (`handoff_take_over`) so the person can complete the step and confirm completion.
public struct InboxHandoffHuman: Sendable, Equatable, Hashable, Codable {
    public static var defaultLocation: String { GoatL10n.sourceText("The agent's workspace") }

    public let location: String
    public let fingerprint: String?
    public let url: String?
    public let userCode: String?
    public let command: String?

    public init(
        location: String,
        fingerprint: String? = nil,
        url: String? = nil,
        userCode: String? = nil,
        command: String? = nil
    ) {
        let trimmed = location.trimmingCharacters(in: .whitespacesAndNewlines)
        self.location = trimmed.isEmpty ? Self.defaultLocation : trimmed
        self.fingerprint = fingerprint?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        self.url = url?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        self.userCode = userCode?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        self.command = command?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

public enum InboxSecretRequestKind: String, Sendable, Equatable, Hashable, Codable {
    case value
    case login
    case card
}

/// RN secret request (`SecretRequestCard.tsx` pending form).
public struct InboxSecretRequest: Sendable, Equatable, Hashable, Codable {
    public let label: String
    public let reason: String
    public let requestKind: InboxSecretRequestKind
    public let placeholder: String?
    public let privacyNote: String?

    public init(
        label: String,
        reason: String,
        requestKind: InboxSecretRequestKind,
        placeholder: String? = nil,
        privacyNote: String? = nil
    ) {
        self.label = label
        self.reason = reason
        self.requestKind = requestKind
        self.placeholder = placeholder
        self.privacyNote = privacyNote
    }
}
