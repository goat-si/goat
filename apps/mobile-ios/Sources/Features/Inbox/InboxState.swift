import Foundation

/// RN `InboxTabScreen` view mode (`grouped` | `focus`).
public enum InboxViewMode: String, CaseIterable, Identifiable, Sendable {
    case grouped = "Grouped"
    case focus = "Focus"

    public var id: String { rawValue }
}

/// RN request-kind filter. Labels are All, Approvals, Questions, Decisions, Handoffs, Secrets.
public enum InboxKindFilter: String, CaseIterable, Identifiable, Sendable {
    case all = "All"
    case approval = "Approvals"
    case userInput = "Questions"
    case decision = "Decisions"
    case handoff = "Handoffs"
    case secret = "Secrets"

    public var id: String { rawValue }

    public func localizedLabel(locale: Locale) -> String {
        switch self {
        case .all:
            return GoatL10n.string(.commonAll, locale: locale)
        case .decision:
            return GoatL10n.string(.settingsDecisions, locale: locale)
        case .approval, .userInput, .handoff, .secret:
            return rawValue
        }
    }

    public var chipID: String {
        switch self {
        case .all: return "all"
        case .approval: return "approval"
        case .userInput: return "userInput"
        case .decision: return "decision"
        case .handoff: return "handoff"
        case .secret: return "secret"
        }
    }

    public func matches(_ kind: InboxDecisionKind) -> Bool {
        switch self {
        case .all: return true
        case .approval: return kind == .approval
        case .userInput: return kind == .userInput
        case .decision: return kind == .decision
        case .handoff: return kind == .handoff
        case .secret: return kind == .secret
        }
    }
}
