import Foundation

/// RN `InboxTabScreen` view mode (`grouped` | `focus`).
public enum InboxViewMode: String, CaseIterable, Identifiable, Sendable {
    case grouped = "Grouped"
    case focus = "Focus"

    public var id: String { rawValue }

    public func localizedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .grouped:
            return GoatL10n.string(forKey: "inbox_mode_grouped", defaultValue: rawValue, locale: locale)
        case .focus:
            return GoatL10n.string(forKey: "inbox_mode_focus", defaultValue: rawValue, locale: locale)
        }
    }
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
        case .approval:
            return GoatL10n.string(forKey: "inbox_filter_approvals", defaultValue: rawValue, locale: locale)
        case .userInput:
            return GoatL10n.string(forKey: "inbox_filter_questions", defaultValue: rawValue, locale: locale)
        case .decision:
            return GoatL10n.string(.settingsDecisions, locale: locale)
        case .handoff:
            return GoatL10n.string(forKey: "inbox_filter_handoffs", defaultValue: rawValue, locale: locale)
        case .secret:
            return GoatL10n.string(forKey: "inbox_filter_secrets", defaultValue: rawValue, locale: locale)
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
