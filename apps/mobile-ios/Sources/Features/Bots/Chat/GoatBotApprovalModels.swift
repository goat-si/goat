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
    public var title: String { localizedTitle(locale: GoatL10n.activeLocale) }

    public func localizedTitle(locale: Locale) -> String {
        switch self {
        case .command: return BotL10n.chatApprovalRunCommand(locale)
        case .fileRead: return BotL10n.chatApprovalReadFile(locale)
        case .fileChange: return BotL10n.chatApprovalChangeFiles(locale)
        case .mcpElicitation: return BotL10n.chatApprovalAppAccess(locale)
        case .permission: return BotL10n.chatApprovalAppPermission(locale)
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
        let locale = GoatL10n.activeLocale
        switch self {
        case .accept: return BotL10n.chatAllowOnce(locale)
        case .acceptForSession: return BotL10n.chatAllowSession(locale)
        case .acceptAlways: return BotL10n.chatAlwaysAllow(locale)
        case .decline: return BotL10n.chatDecline(locale)
        case .cancel: return BotL10n.chatApprovalCancel(locale)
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

    public static var question: String { BotL10n.chatWhyAsked(GoatL10n.activeLocale) }

    public var explanation: String { localizedExplanation(locale: GoatL10n.activeLocale) }

    public func localizedExplanation(locale: Locale) -> String {
        switch self {
        case .askRule: return BotL10n.chatFullAccessAskRule(locale)
        case .safetyCheck: return BotL10n.chatFullAccessSafetyCheck(locale)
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
    /// Asks for one app on the computer, which can be allowed for this conversation until it is revoked.
    public let isAppGrant: Bool
    /// Structured `human_approval/1` signed display fields when present on the request.
    public let humanApproval: HumanApprovalCardView?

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
        isCut: Bool = false,
        isAppGrant: Bool = false,
        humanApproval: HumanApprovalCardView? = nil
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
        self.isAppGrant = isAppGrant
        self.humanApproval = humanApproval
    }

    /// RN ChildThreadApprovals heading (ChildThreadApprovals.tsx:38-40); the own chat falls back to "this chat".
    public var heading: String { localizedHeading(locale: GoatL10n.activeLocale) }

    public func localizedHeading(locale: Locale) -> String {
        let title = threadTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        return title.isEmpty ? BotL10n.chatApprovalFromThisChat(locale) : BotL10n.chatApprovalFrom(title, locale)
    }
}

public enum GoatBotApprovalCopy {
    public static var notResumable: String { BotL10n.notResumable(GoatL10n.activeLocale) }
    public static var cannotOperate: String { BotL10n.chatApprovalCannotRespond(GoatL10n.activeLocale) }
    public static var closedTitle: String { BotL10n.requestClosedTitle(GoatL10n.activeLocale) }
    public static var closedDetail: String { BotL10n.requestClosedDetail(GoatL10n.activeLocale) }
    public static var waiting: String { BotL10n.chatApprovalWaiting(GoatL10n.activeLocale) }
    public static var failedFallback: String { BotL10n.chatApprovalSubmitFailed(GoatL10n.activeLocale) }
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
    static func standard(_ locale: Locale) -> [GoatBotApprovalOption] {
        [
            GoatBotApprovalOption(decision: .accept, label: BotL10n.chatAllowOnce(locale)),
            GoatBotApprovalOption(decision: .acceptForSession, label: BotL10n.chatAllowSession(locale)),
            GoatBotApprovalOption(decision: .decline, label: BotL10n.chatDecline(locale)),
        ]
    }
    static func singleCall(_ locale: Locale) -> [GoatBotApprovalOption] {
        [
            GoatBotApprovalOption(decision: .accept, label: BotL10n.chatAllowOnce(locale)),
            GoatBotApprovalOption(decision: .decline, label: BotL10n.chatDecline(locale)),
        ]
    }
    static func signIn(_ locale: Locale) -> [GoatBotApprovalOption] {
        [
            GoatBotApprovalOption(decision: .accept, label: BotL10n.chatApprovalContinue(locale)),
            GoatBotApprovalOption(decision: .cancel, label: BotL10n.chatApprovalCancel(locale)),
        ]
    }
    static func computerUseResume(_ locale: Locale) -> [GoatBotApprovalOption] {
        [
            GoatBotApprovalOption(decision: .accept, label: BotL10n.chatApprovalResume(locale)),
            GoatBotApprovalOption(decision: .decline, label: BotL10n.chatApprovalKeepPaused(locale)),
        ]
    }
    static func computerUsePermission(_ locale: Locale) -> [GoatBotApprovalOption] {
        [
            GoatBotApprovalOption(decision: .accept, label: BotL10n.chatApprovalCheckAgain(locale)),
            GoatBotApprovalOption(decision: .cancel, label: BotL10n.chatApprovalNotNow(locale)),
        ]
    }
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
    goatBotApprovalPresentation(approval, locale: GoatL10n.activeLocale)
}

/// The `appName` values compared here are what the host sends, so they stay English.
public func goatBotApprovalPresentation(_ approval: GoatBotApproval, locale: Locale) -> GoatBotApprovalPresentation {
    let appName = approval.appName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    let isComputerUseID = approval.requestID.hasPrefix("cua_")
    let combined = "\(appName) \(approval.detail ?? "") \(approval.reason ?? "")"

    let base: (badge: String, title: String, symbol: String, fallback: [GoatBotApprovalOption])
    if approval.humanApproval != nil {
        // Structured human_approval/1 cards always use a fixed localized title, never untrusted root text.
        base = (
            BotL10n.chatApprovalNeeded(locale),
            approval.requestKind.localizedTitle(locale: locale),
            "exclamationmark.shield",
            goatBotMatches(goatBotSingleCallTextPattern, combined)
                ? GoatBotApprovalFallbackOptions.singleCall(locale)
                : GoatBotApprovalFallbackOptions.standard(locale)
        )
    } else if appName == "Sign in" {
        base = (
            BotL10n.chatSignInRequired(locale), BotL10n.chatSignIn(locale),
            "person.crop.circle", GoatBotApprovalFallbackOptions.signIn(locale)
        )
    } else if appName == "Computer use paused" || (isComputerUseID && !approval.isAppGrant && goatBotMatches(goatBotHumanPausePattern, combined)) {
        base = (
            BotL10n.chatComputerUsePaused(locale), BotL10n.chatComputerUseResume(locale),
            "pause", GoatBotApprovalFallbackOptions.computerUseResume(locale)
        )
    } else if appName == "Computer use permission"
        || (isComputerUseID && !approval.isAppGrant && goatBotMatches(goatBotPermissionTextPattern, combined)) {
        base = (
            BotL10n.chatComputerUsePermission(locale),
            BotL10n.chatPermissionRequired(locale),
            "desktopcomputer",
            GoatBotApprovalFallbackOptions.computerUsePermission(locale)
        )
    } else if appName.hasPrefix("Computer use") || isComputerUseID {
        let target = appName.hasPrefix("Computer use:")
            ? String(appName.dropFirst("Computer use:".count)).trimmingCharacters(in: .whitespaces)
            : appName
        base = (
            BotL10n.chatComputerUseApproval(locale),
            target.isEmpty ? BotL10n.chatComputerUse(locale) : target,
            "desktopcomputer",
            approval.isAppGrant ? GoatBotApprovalFallbackOptions.standard(locale) : GoatBotApprovalFallbackOptions.singleCall(locale)
        )
    } else {
        base = (
            BotL10n.chatApprovalNeeded(locale),
            appName.isEmpty ? approval.requestKind.localizedTitle(locale: locale) : appName,
            "exclamationmark.shield",
            goatBotMatches(goatBotSingleCallTextPattern, combined)
                ? GoatBotApprovalFallbackOptions.singleCall(locale)
                : GoatBotApprovalFallbackOptions.standard(locale)
        )
    }
    let fallback = approval.mayOfferSession ? base.fallback : base.fallback.filter { $0.decision != .acceptForSession }
    let options = (approval.options.isEmpty ? fallback : approval.options).uniqued()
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
    public var hiddenNote: String? { localizedHiddenNote(locale: GoatL10n.activeLocale) }

    public func localizedHiddenNote(locale: Locale) -> String? {
        guard hiddenLength > 0 else { return nil }
        let count = hiddenLength.formatted()
        return hiddenLength == 1
            ? BotL10n.chatHiddenOneCharacter(count, locale)
            : BotL10n.chatHiddenCharacters(count, locale)
    }
}
