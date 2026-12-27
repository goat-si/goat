import Foundation

// Wave 12E-iOS models. Native port of the shipped React Native review, decision history and prompt-link screens on
// origin/goat2. Every rule cites its RN source so parity can be checked line by line. The live bridge attaches later
// through the two service protocols below; this file edits no existing seam.

// MARK: - Shared formatting

public enum ReviewAndDecisionsFormatting {
    /// RN 'relativeTime' (apps/mobile/src/lib/time.ts:13-30): '<1m', 'Nm', 'Nh', 'Nd'.
    public static func relativeTime(fromMs timestampMs: UInt64, nowMs: UInt64) -> String {
        let deltaSeconds = nowMs > timestampMs ? (nowMs - timestampMs) / 1000 : 0
        if deltaSeconds < 60 { return GoatL10n.sourceText("<1m") }
        let minutes = deltaSeconds / 60
        if minutes < 60 { return GoatL10n.sourceText("\(minutes)m") }
        let hours = minutes / 60
        if hours < 24 { return GoatL10n.sourceText("\(hours)h") }
        return GoatL10n.sourceText("\(hours / 24)d")
    }

    /// RN 'formatSettingsError' (apps/mobile/src/features/settings/components/settingsErrorCopy.ts): keeps a clean
    /// sentence, drops raw transport dumps, stack frames and '[object X]' strings in favor of the fallback.
    public static func settingsErrorMessage(_ error: any Error, fallback: String) -> String {
        let raw = (error as? any LocalizedError)?.errorDescription ?? ""
        return settingsErrorMessage(raw: raw, fallback: fallback)
    }

    public static func settingsErrorMessage(raw: String, fallback: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return fallback }
        if trimmed.range(of: #"^\[object\s+\w+\]$"#, options: .regularExpression) != nil { return fallback }
        let stackFrame = #"(?m)^\s*at\s+\S+\s+\(.+:\d+:\d+\)"#
        var candidate = trimmed
        if trimmed.range(of: stackFrame, options: .regularExpression) != nil {
            candidate = trimmed.components(separatedBy: .newlines).first?
                .trimmingCharacters(in: .whitespaces) ?? ""
        }
        if candidate.isEmpty { return fallback }
        if candidate.range(of: stackFrame, options: .regularExpression) != nil { return fallback }
        let dump = #"(?i)(?:^|\b)(?:TypeError|ReferenceError|SyntaxError|RangeError|URIError|AbortError|FetchError):|(?:JSON\s+Parse\s+error|Unexpected\s+token\s+.+\s+in\s+JSON|Unexpected\s+end\s+of\s+JSON|ECONNREFUSED|ECONNRESET|ENOTFOUND|ETIMEDOUT|EAI_AGAIN|Network\s+request\s+failed|Failed\s+to\s+fetch|Load\s+failed|Malformed\s+[\w\s-]+\s+response\s+from\s+host)|<!doctype\s+html|<html[\s>]"#
        if candidate.range(of: dump, options: .regularExpression) != nil { return fallback }
        return candidate
    }

    /// The message of a failed provider action, or the RN fallback for that screen.
    static func actionErrorMessage(_ error: any Error, fallback: String) -> String {
        let message = PullRequestErrorText.shown((error as? any LocalizedError)?.errorDescription ?? "", of: error)
        return message.isEmpty ? fallback : message
    }
}

// MARK: - Decision history (apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx)

/// RN durable decision status (packages/contracts/src/decisions.ts:9).
public enum DecisionHistoryStatus: String, CaseIterable, Sendable, Equatable, Hashable, Codable {
    case open
    case answered
    case expired
    case withdrawn

    /// RN 'decisionStatusLabel' (SettingsDecisionInboxRouteScreen.tsx:24-35).
    public var label: String {
        switch self {
        case .open: return GoatL10n.sourceTextInContext("state", "Open")
        case .answered: return GoatL10n.sourceText("Answered")
        case .expired: return GoatL10n.sourceText("Expired")
        case .withdrawn: return GoatL10n.sourceText("Withdrawn")
        }
    }
}

public struct DecisionHistoryOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let consequence: String?

    public init(id: String, label: String, consequence: String? = nil) {
        self.id = id
        self.label = label
        self.consequence = consequence
    }
}

public struct DecisionHistoryQuestionOption: Sendable, Equatable, Hashable {
    public let label: String
    public let description: String
    public let value: String?

    public init(label: String, description: String, value: String? = nil) {
        self.label = label
        self.description = description
        self.value = value
    }

    public var key: String { value ?? label }
}

public struct DecisionHistoryQuestion: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let question: String
    public let options: [DecisionHistoryQuestionOption]

    public init(id: String, question: String, options: [DecisionHistoryQuestionOption]) {
        self.id = id
        self.question = question
        self.options = options
    }
}

/// RN 'DecisionItem' fields the history screen reads (SettingsDecisionInboxRouteScreen.tsx:189-247).
public struct DecisionHistoryItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let environmentID: String?
    public let host: String?
    public let title: String
    public let context: String
    public let status: DecisionHistoryStatus
    public let requiredProfile: String
    public let humanRequired: Bool
    public let pendingQuestions: [DecisionHistoryQuestion]
    public let options: [DecisionHistoryOption]
    public let recommendedOptionID: String?
    public let answer: String?
    public let answeredBy: String?
    public let answeredByLabel: String?
    public let expiresAt: Date?

    public init(
        id: String,
        environmentID: String? = nil,
        host: String? = nil,
        title: String,
        context: String,
        status: DecisionHistoryStatus,
        requiredProfile: String,
        humanRequired: Bool = false,
        pendingQuestions: [DecisionHistoryQuestion] = [],
        options: [DecisionHistoryOption] = [],
        recommendedOptionID: String? = nil,
        answer: String? = nil,
        answeredBy: String? = nil,
        answeredByLabel: String? = nil,
        expiresAt: Date? = nil
    ) {
        self.id = id
        self.environmentID = environmentID
        self.host = host
        self.title = title
        self.context = context
        self.status = status
        self.requiredProfile = requiredProfile
        self.humanRequired = humanRequired
        self.pendingQuestions = pendingQuestions
        self.options = options
        self.recommendedOptionID = recommendedOptionID
        self.answer = answer
        self.answeredBy = answeredBy
        self.answeredByLabel = answeredByLabel
        self.expiresAt = expiresAt
    }

    /// RN row key (SettingsDecisionInboxRouteScreen.tsx:190-194).
    public func rowKey(sectionEnvironmentID: String) -> String {
        "\(environmentID ?? sectionEnvironmentID)|\(host ?? "")|\(id)"
    }
}

public struct DecisionHistoryUnavailableHost: Sendable, Equatable, Hashable {
    public let host: String
    public let message: String

    public init(host: String, message: String) {
        self.host = host
        self.message = message
    }
}

public struct DecisionHistoryPage: Sendable, Equatable {
    public let items: [DecisionHistoryItem]
    public let truncated: Bool
    public let unavailableHosts: [DecisionHistoryUnavailableHost]

    public init(items: [DecisionHistoryItem], truncated: Bool = false, unavailableHosts: [DecisionHistoryUnavailableHost] = []) {
        self.items = items
        self.truncated = truncated
        self.unavailableHosts = unavailableHosts
    }
}

/// A selected, connected machine whose decisions the screen lists (RN 'selectedTargets').
public struct DecisionHistoryEnvironment: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String

    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }
}

/// RN 'savedConnectionsById' emptiness and 'selectedTargets' (SettingsDecisionInboxRouteScreen.tsx:62-71).
public struct DecisionHistoryTargets: Sendable, Equatable {
    public let hasPairedMachines: Bool
    public let environments: [DecisionHistoryEnvironment]

    public init(hasPairedMachines: Bool, environments: [DecisionHistoryEnvironment]) {
        self.hasPairedMachines = hasPairedMachines
        self.environments = environments
    }
}

public enum DecisionHistoryRules {
    /// RN query limit (SettingsDecisionInboxRouteScreen.tsx:131).
    public static let pageLimit = 100

    /// RN 'decisionProfileLabel' (SettingsDecisionInboxRouteScreen.tsx:37-58).
    public static func profileLabel(_ profile: String) -> String {
        switch profile.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "owner": return GoatL10n.sourceTextInContext("role", "Owner")
        case "worker": return GoatL10n.sourceTextInContext("role", "Worker")
        case "operator": return GoatL10n.sourceTextInContext("role", "Operator")
        case "reviewer": return GoatL10n.sourceTextInContext("role", "Reviewer")
        case "admin": return GoatL10n.sourceTextInContext("role", "Admin")
        case "member": return GoatL10n.sourceTextInContext("role", "Member")
        case "maintainer": return GoatL10n.sourceTextInContext("role", "Maintainer")
        case "readonly", "read-only": return GoatL10n.sourceText("Read-only")
        default: return GoatL10n.sourceText("Answer as: \(profile)")
        }
    }

    /// RN status line (SettingsDecisionInboxRouteScreen.tsx:200-204).
    public static func statusLine(_ item: DecisionHistoryItem) -> String {
        var line = "\(item.status.label) · \(profileLabel(item.requiredProfile))"
        if item.humanRequired { line += " · \(GoatL10n.sourceText("Human response required"))" }
        if let host = item.host, !host.isEmpty { line += " · \(host)" }
        return line
    }

    /// RN option line (SettingsDecisionInboxRouteScreen.tsx:219-228).
    public static func optionLine(_ option: DecisionHistoryOption, recommendedOptionID: String?) -> String {
        let label = recommendedOptionID == option.id ? GoatL10n.sourceText("\(option.label) (recommended)") : option.label
        guard let consequence = option.consequence, !consequence.isEmpty else { return label }
        return "\(label): \(consequence)"
    }

    /// RN question option line (SettingsDecisionInboxRouteScreen.tsx:208-215).
    public static func questionOptionLine(_ option: DecisionHistoryQuestionOption) -> String {
        "\(option.label): \(option.description)"
    }

    /// Options show only when the item has no pending questions (SettingsDecisionInboxRouteScreen.tsx:218).
    public static func showsOptions(_ item: DecisionHistoryItem) -> Bool {
        item.pendingQuestions.isEmpty
    }

    /// RN answered line (SettingsDecisionInboxRouteScreen.tsx:229-239).
    public static func answeredLine(_ item: DecisionHistoryItem) -> String? {
        guard let answer = item.answer, !answer.isEmpty else { return nil }
        let label = item.options.first { $0.id == answer }?.label ?? answer
        var line = GoatL10n.sourceText("Answered: \(label)")
        if let by = item.answeredByLabel ?? item.answeredBy, !by.isEmpty { line += " · \(by)" }
        return line
    }

    /// RN 'Expires {date}' with the formatting locale (SettingsDecisionInboxRouteScreen.tsx:240-246).
    public static func expiresLine(_ item: DecisionHistoryItem, locale: Locale = .current, timeZone: TimeZone = .current) -> String? {
        guard let expiresAt = item.expiresAt else { return nil }
        var style = Date.FormatStyle(date: .numeric, time: .standard)
        style.locale = locale
        style.timeZone = timeZone
        return GoatL10n.sourceText("Expires \(expiresAt.formatted(style))")
    }

    public static func unavailableHostLine(_ failure: DecisionHistoryUnavailableHost) -> String {
        "\(failure.host): \(failure.message)"
    }

    public static func toggleTitle(includeClosed: Bool) -> String {
        includeClosed ? GoatL10n.sourceText("Show open only") : GoatL10n.sourceText("Show answered and expired")
    }

    /// RN empty copy (SettingsDecisionInboxRouteScreen.tsx:174-185).
    public static func emptyTitle(includeClosed: Bool) -> String {
        includeClosed ? GoatL10n.sourceText("No decisions yet.") : GoatL10n.sourceText("No open decisions.")
    }

    public static func emptyDetail(includeClosed: Bool) -> String {
        includeClosed
            ? GoatL10n.sourceText("Decisions requested by agents on this machine will appear here.")
            : GoatL10n.sourceText("When an agent needs a choice or approval, it appears here and in the Inbox tab.")
    }

    public static var title: String { GoatL10n.sourceText("Decision inbox") }
    public static var intro: String { GoatL10n.sourceText("Decisions your agents asked for. Answer open decisions in the Inbox tab.") }
    public static var unpairedMessage: String { GoatL10n.sourceText("Pair a machine to see the decisions its agents ask for.") }
    public static var pairMachineTitle: String { GoatL10n.sourceText("Pair a machine") }
    public static var disconnectedMessage: String { GoatL10n.sourceText("Decisions show here when a paired machine is connected.") }
    public static var refreshTitle: String { GoatL10n.sourceText("Refresh") }
    public static var loadErrorFallback: String { GoatL10n.sourceText("Could not load decisions. Try Refresh.") }
    /// What a section keeps for a failure without words of its own, so it follows a change of language.
    static let storedLoadError = "Could not load decisions. Try Refresh."
    public static var loadingMessage: String { GoatL10n.sourceText("Loading decisions…") }
    public static var truncatedMessage: String { GoatL10n.sourceText("Some decisions are not shown.") }
}

public protocol DecisionHistoryService: Sendable {
    func loadTargets() async -> DecisionHistoryTargets
    /// RN 'serverEnvironment.decisionItems' with 'limit: 100' and 'status: "open"' unless closed items are included.
    func loadDecisions(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage
}
