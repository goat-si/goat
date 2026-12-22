import Foundation

// Native port of shipping RN GOAT Bot types; every visible string is copied from the RN source cited beside it.

// MARK: - Approvals (threads/PendingApprovalCard.tsx, threads/ChildThreadApprovals.tsx)

public enum GoatBotApprovalRequestKind: String, Sendable, Equatable, Hashable {
    case command
    case fileRead = "file-read"
    case fileChange = "file-change"
    case mcpElicitation = "mcp-elicitation"
    case permission

    /// RN APPROVAL_TITLE (PendingApprovalCard.tsx:80-86).
    public var title: String {
        switch self {
        case .command: return "Run a command"
        case .fileRead: return "Read a file"
        case .fileChange: return "Change files"
        case .mcpElicitation: return "App access"
        case .permission: return "App permission"
        }
    }
}

public enum GoatBotApprovalDecision: String, Sendable, Equatable, Hashable {
    case accept
    case acceptForSession
    case acceptAlways
    case decline
    case cancel

    /// Used when a request names a choice without words for it.
    var fallbackLabel: String {
        switch self {
        case .accept: return "Allow once"
        case .acceptForSession: return "Allow session"
        case .acceptAlways: return "Always allow"
        case .decline: return "Decline"
        case .cancel: return "Cancel"
        }
    }
}

public struct GoatBotApprovalOption: Sendable, Equatable, Hashable {
    public let decision: GoatBotApprovalDecision
    public let label: String
    public let warning: String?

    public init(decision: GoatBotApprovalDecision, label: String, warning: String? = nil) {
        self.decision = decision
        self.label = label
        self.warning = warning
    }

    /// RN Button tone: only the accept decision is primary (PendingApprovalCard.tsx:269).
    public var isPrimary: Bool { decision == .accept }
}

/// RN ProviderApprovalResponseCapability "live" | "not_resumable".
public enum GoatBotApprovalResponseCapability: Sendable, Equatable, Hashable {
    case live
    case notResumable
}

/// RN ProviderApprovalFullAccessOverride (client-runtime state/threadRequests.ts:321-329).
public enum GoatBotFullAccessOverride: Sendable, Equatable, Hashable {
    case askRule
    case safetyCheck

    public static let question = "Why am I being asked this?"

    public var explanation: String {
        switch self {
        case .askRule:
            return "Full access skips approvals, but an ask rule in the agent's own settings matches this action, so it still asks. Remove or narrow that rule to stop these prompts."
        case .safetyCheck:
            return "Full access skips approvals, but the agent still stops for a few safety checks of its own that no setting can skip, such as a delete whose path it can't verify. GOAT can't turn these off, so check the request and approve it if it's what you expect."
        }
    }
}

public struct GoatBotApproval: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { requestID }
    public let requestID: String
    /// The thread that asked; the card heading reads "Approval from {threadTitle}".
    public let threadTitle: String
    public let requestKind: GoatBotApprovalRequestKind
    public let appName: String?
    public let detail: String?
    public let reason: String?
    /// Server options; empty means the presentation's fallback options apply.
    public let options: [GoatBotApprovalOption]
    public let responseCapability: GoatBotApprovalResponseCapability
    /// RN canOperateThread: this connection holds the operate scope.
    public let canOperate: Bool
    public let fullAccessOverride: GoatBotFullAccessOverride?
    /// The request named its own choices or its kind allows a session grant. False keeps a fallback from adding one.
    public let mayOfferSession: Bool
    /// The computer sent only the start of this request, so nobody can judge it here; its thread shows all of it.
    public let isCut: Bool

    public init(
        requestID: String,
        threadTitle: String,
        requestKind: GoatBotApprovalRequestKind,
        appName: String? = nil,
        detail: String? = nil,
        reason: String? = nil,
        options: [GoatBotApprovalOption] = [],
        responseCapability: GoatBotApprovalResponseCapability = .live,
        canOperate: Bool = true,
        fullAccessOverride: GoatBotFullAccessOverride? = nil,
        mayOfferSession: Bool = true,
        isCut: Bool = false
    ) {
        self.requestID = requestID
        self.threadTitle = threadTitle
        self.requestKind = requestKind
        self.appName = appName
        self.detail = detail
        self.reason = reason
        self.options = options
        self.responseCapability = responseCapability
        self.canOperate = canOperate
        self.fullAccessOverride = fullAccessOverride
        self.mayOfferSession = mayOfferSession
        self.isCut = isCut
    }

    /// RN ChildThreadApprovals heading (ChildThreadApprovals.tsx:38-40); the own chat falls back to "this chat".
    public var heading: String {
        let title = threadTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        return "Approval from \(title.isEmpty ? "this chat" : title)"
    }
}

public enum GoatBotApprovalCopy {
    public static let notResumable = "The provider process for this request is no longer available. Interrupt or restart the run to continue."
    public static let cannotOperate = "This connection cannot respond to approvals."
    public static let closedTitle = "This request is no longer open"
    public static let closedDetail = "Another device may have answered it, or the agent closed it. Nothing more to do here."
    public static let waiting = "Waiting for thread update…"
    public static let failedFallback = "Failed to submit approval decision."
}

public struct GoatBotApprovalPresentation: Sendable, Equatable {
    public let badge: String
    public let title: String
    /// SF Symbol drawn monochrome beside the badge.
    public let symbolName: String
    /// Server options when present, else the fallback set.
    public let options: [GoatBotApprovalOption]
    public let warning: String?
}

private enum GoatBotApprovalFallbackOptions {
    static let standard = [
        GoatBotApprovalOption(decision: .accept, label: "Allow once"),
        GoatBotApprovalOption(decision: .acceptForSession, label: "Allow session"),
        GoatBotApprovalOption(decision: .decline, label: "Decline"),
    ]
    static let singleCall = [
        GoatBotApprovalOption(decision: .accept, label: "Allow once"),
        GoatBotApprovalOption(decision: .decline, label: "Decline"),
    ]
    static let signIn = [
        GoatBotApprovalOption(decision: .accept, label: "Continue"),
        GoatBotApprovalOption(decision: .cancel, label: "Cancel"),
    ]
    static let computerUseResume = [
        GoatBotApprovalOption(decision: .accept, label: "Resume"),
        GoatBotApprovalOption(decision: .decline, label: "Keep paused"),
    ]
    static let computerUsePermission = [
        GoatBotApprovalOption(decision: .accept, label: "Check again"),
        GoatBotApprovalOption(decision: .cancel, label: "Not now"),
    ]
}

private func goatBotMatches(_ pattern: String, _ text: String) -> Bool {
    text.range(of: pattern, options: [.regularExpression, .caseInsensitive]) != nil
}

private let goatBotHumanPausePattern =
    #"paused,\s*you\s+used\s+the\s+screen|stopped\s+sending\s+input\s+to\s+apps\s+when\s+you\s+used\s+the\s+mouse\s+or\s+keyboard"#
private let goatBotPermissionTextPattern =
    #"accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation"#
private let goatBotSingleCallTextPattern = #"this\s+exact\s+single\s+call\s+only|code[\s_-]*cell"#

/// RN resolveApprovalPresentation + option choice (PendingApprovalCard.tsx:95-157).
public func goatBotApprovalPresentation(_ approval: GoatBotApproval) -> GoatBotApprovalPresentation {
    let appName = approval.appName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    let isComputerUseID = approval.requestID.hasPrefix("cua_")
    let combined = "\(appName) \(approval.detail ?? "") \(approval.reason ?? "")"

    let base: (badge: String, title: String, symbol: String, fallback: [GoatBotApprovalOption])
    if appName == "Sign in" {
        base = ("Sign-in required", "Sign in", "person.crop.circle", GoatBotApprovalFallbackOptions.signIn)
    } else if appName == "Computer use paused" || (isComputerUseID && goatBotMatches(goatBotHumanPausePattern, combined)) {
        base = ("Computer use paused", "Resume computer use", "pause", GoatBotApprovalFallbackOptions.computerUseResume)
    } else if appName == "Computer use permission"
        || (isComputerUseID && goatBotMatches(goatBotPermissionTextPattern, combined)) {
        base = (
            "Computer use permission",
            "Permission required",
            "desktopcomputer",
            GoatBotApprovalFallbackOptions.computerUsePermission
        )
    } else if appName.hasPrefix("Computer use") || isComputerUseID {
        let target = appName.hasPrefix("Computer use:")
            ? String(appName.dropFirst("Computer use:".count)).trimmingCharacters(in: .whitespaces)
            : appName
        base = (
            "Computer use approval",
            target.isEmpty ? "Computer use" : target,
            "desktopcomputer",
            GoatBotApprovalFallbackOptions.singleCall
        )
    } else {
        base = (
            "Approval needed",
            appName.isEmpty ? approval.requestKind.title : appName,
            "exclamationmark.shield",
            goatBotMatches(goatBotSingleCallTextPattern, combined)
                ? GoatBotApprovalFallbackOptions.singleCall
                : GoatBotApprovalFallbackOptions.standard
        )
    }
    let fallback = approval.mayOfferSession ? base.fallback : base.fallback.filter { $0.decision != .acceptForSession }
    let options = approval.options.isEmpty ? fallback : approval.options
    return GoatBotApprovalPresentation(
        badge: base.badge,
        title: base.title,
        symbolName: base.symbol,
        options: options,
        warning: options.first(where: { $0.warning != nil })?.warning
    )
}

/// RN approvalTextParts head/tail cut (client-runtime state/threadRequests.ts:188-192, 273-284), in UTF-16 units.
public struct GoatBotApprovalText: Sendable, Equatable {
    public let head: String
    public let hiddenLength: Int
    public let tail: String

    public static let limit = 100_000
    public static let tailLength = 4_000

    public init(_ text: String, limit: Int = GoatBotApprovalText.limit, tailLength: Int = GoatBotApprovalText.tailLength) {
        let units = Array(text.utf16)
        guard units.count > limit else {
            head = text
            hiddenLength = 0
            tail = ""
            return
        }
        let keptTail = max(0, min(tailLength, limit))
        var headEnd = max(0, limit - keptTail)
        if headEnd > 0, headEnd < units.count, UTF16.isLeadSurrogate(units[headEnd - 1]) { headEnd -= 1 }
        var tailStart = units.count - keptTail
        if tailStart > 0, tailStart < units.count, UTF16.isTrailSurrogate(units[tailStart]) { tailStart += 1 }
        head = String(decoding: units[0..<headEnd], as: UTF16.self)
        tail = String(decoding: units[tailStart...], as: UTF16.self)
        hiddenLength = tailStart - headEnd
    }

    /// RN note (PendingApprovalCard.tsx:209-213).
    public var hiddenNote: String? {
        guard hiddenLength > 0 else { return nil }
        let count = hiddenLength.formatted()
        return hiddenLength == 1
            ? "… \(count) character in the middle is not shown. The text ends with:"
            : "… \(count) characters in the middle are not shown. The text ends with:"
    }
}
