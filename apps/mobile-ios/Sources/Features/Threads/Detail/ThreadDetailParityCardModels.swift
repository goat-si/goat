import Foundation

/// In-thread secret request card projected from canonical `request.opened(kind: "secret")` (`entry["secret"]`)
/// or `item.completed(type: "secret_request")` (RN `SecretRequestCard.tsx`, `secretRequest.ts:18-30`).
public struct ThreadSecretRequestCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let label: String
    public let reason: String
    public let placeholder: String?
    public let requestKind: InboxSecretRequestKind
    /// Canonical `RequestSecret.delivery` (`"file"` lets the agent's commands read the value for 24h).
    public let delivery: String?
    /// Canonical `RequestSecret.siteOrigin` (`http(s)` origin for login/card/password fill).
    public let siteOrigin: String?
    public let canRespond: Bool
    public let resolutionLabel: String?
    /// Saved items, connection and preview, when the host sends them.
    public let vault: SecretVaultDetails?

    public init(
        decisionID: String,
        label: String,
        reason: String = "",
        placeholder: String? = nil,
        requestKind: InboxSecretRequestKind = .value,
        delivery: String? = nil,
        siteOrigin: String? = nil,
        canRespond: Bool = true,
        resolutionLabel: String? = nil,
        vault: SecretVaultDetails? = nil
    ) {
        self.decisionID = decisionID
        self.label = label
        self.reason = reason
        self.placeholder = placeholder
        self.requestKind = requestKind
        self.delivery = delivery
        self.siteOrigin = siteOrigin
        self.canRespond = canRespond
        self.resolutionLabel = resolutionLabel
        self.vault = vault
    }

    public var isPending: Bool { resolutionLabel == nil }

    /// Exact port of `secretRequestPrivacyNote` (`packages/goat2-client/runtime/secretRequest.ts:18-30`).
    /// A `file` request lets the agent's commands read the value for 24 hours, so the card never promises more.
    public var privacyNote: String {
        if let origin = siteOrigin, !origin.isEmpty {
            switch requestKind {
            case .card:
                return GoatL10n.sourceText("The agent gets only a reference. GOAT fills this card on \(origin)")
            case .login:
                return GoatL10n.sourceText("The agent gets only a reference. GOAT fills this login on \(origin)")
            case .value:
                return GoatL10n.sourceText("The agent gets only a reference. GOAT types it into a password field on \(origin)")
            }
        }
        if delivery?.lowercased() == "file" {
            return GoatL10n.sourceText("Kept out of chat, in a private file this agent's commands can read for 24 hours")
        }
        return GoatL10n.sourceText("Stored securely, never shown to the agent")
    }

    func with(vault: SecretVaultDetails?) -> ThreadSecretRequestCard {
        ThreadSecretRequestCard(
            decisionID: decisionID, label: label, reason: reason, placeholder: placeholder, requestKind: requestKind, delivery: delivery,
            siteOrigin: siteOrigin, canRespond: canRespond, resolutionLabel: resolutionLabel, vault: vault
        )
    }

    public func resolved(_ outcomeLabel: String) -> ThreadSecretRequestCard {
        ThreadSecretRequestCard(
            decisionID: decisionID,
            label: self.label,
            reason: reason,
            placeholder: placeholder,
            requestKind: requestKind,
            delivery: delivery,
            siteOrigin: siteOrigin,
            canRespond: canRespond,
            resolutionLabel: outcomeLabel,
            vault: vault
        )
    }
}

/// Target surface of an in-thread human handoff (`crates/goat2-contracts/src/handoff_request.rs:140-156`).
public enum ThreadHumanHandoffTarget: String, Sendable, Equatable, Hashable, Codable {
    case desktop
    case browser
    case phone
    case other
}

/// Lifecycle state of an in-thread human handoff request (RN `Handoff["state"]`, `HumanHandoffCard.tsx:48-65`).
public enum ThreadHumanHandoffState: String, Sendable, Equatable, Hashable, Codable {
    case pending
    case opened
    case completed
    case declined
    case cancelled
    case expired
    case failed

    public var isPending: Bool { self == .pending || self == .opened }

    /// The state in English. The Inbox compares it, so the text on screen comes from InboxWireWords.
    public var displayLabel: String {
        switch self {
        case .pending: return "Pending"
        case .opened: return "Opened"
        case .completed: return "Approved"
        case .declined: return "Declined"
        case .cancelled: return "Cancelled"
        case .expired: return "Expired"
        case .failed: return "Failed"
        }
    }
}

/// In-thread human handoff card projected from `request.opened(kind: "handoff")` or
/// `item.completed(type: "human_handoff")` (RN `HumanHandoffCard.tsx`).
public struct ThreadHumanHandoffCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let title: String
    public let reason: String
    /// Canonical `RequestHandoff.location` (where the person finds the step; never a URL).
    public let location: String?
    public let kindLabel: String
    public let target: ThreadHumanHandoffTarget
    public let state: ThreadHumanHandoffState
    public let canCancel: Bool
    public let canRespond: Bool
    public let expiresAt: String?
    /// GOAT handoff target path (`handoff.target.path`), e.g. `computer_use.grant`.
    public let targetPath: String?
    /// Why only a person can do it, in the word of the host.
    public let need: String?
    /// The agent's browser tab that waits for the person.
    public let tabID: String?

    /// RN `COMPUTER_USE_GRANT_HANDOFF_PATH` (`packages/contracts/src/handoff.ts:98`).
    public static let computerUseGrantPath = "computer_use.grant"

    public init(
        decisionID: String,
        title: String,
        reason: String = "",
        location: String? = nil,
        kindLabel: String = "Handoff",
        target: ThreadHumanHandoffTarget = .other,
        state: ThreadHumanHandoffState = .pending,
        canCancel: Bool = true,
        canRespond: Bool = true,
        expiresAt: String? = nil,
        targetPath: String? = nil,
        need: String? = nil,
        tabID: String? = nil
    ) {
        self.decisionID = decisionID
        self.title = title
        self.reason = reason
        self.location = location
        self.kindLabel = kindLabel
        self.target = target
        self.state = state
        self.canCancel = canCancel
        self.canRespond = canRespond
        self.expiresAt = expiresAt
        self.targetPath = targetPath
        self.need = need
        self.tabID = tabID
    }

    public var isPending: Bool { state.isPending }

    private func needLabel(_ locale: Locale) -> String? {
        switch need {
        case "captcha": RemoteBrowserL10n.string(.needCaptcha, locale: locale)
        case "auth_wall", "oauth": GoatL10n.sourceText("Sign-in", locale: locale)
        case "two_factor": GoatL10n.sourceText("Verification code", locale: locale)
        case "payment": RemoteBrowserL10n.string(.needPayment, locale: locale)
        default: nil
        }
    }

    /// When an approved computer use grant ends, while it still lasts; else nil.
    public func computerUseGrantLiveUntil(now: Date) -> Date? {
        // RN `computerUseGrantLiveUntil` (`packages/contracts/src/handoff.ts:154-164`).
        guard targetPath == Self.computerUseGrantPath, state == .completed,
              let until = expiresAt.flatMap(ThreadParityTimestampFormatter.parse), until > now else { return nil }
        return until
    }

    public var targetMetaLabel: String {
        let locale = GoatL10n.activeLocale
        let place = switch target {
        case .desktop: GoatL10n.sourceText("Desktop", locale: locale)
        case .browser: GoatL10n.sourceText("Browser", locale: locale)
        case .phone: GoatL10n.sourceText("Phone", locale: locale)
        case .other: InboxWireWords.localized(kindLabel, locale)
        }
        return "\(needLabel(locale) ?? place) · \(InboxWireWords.localized(state.displayLabel, locale))"
    }

    public func withState(_ next: ThreadHumanHandoffState) -> ThreadHumanHandoffCard {
        ThreadHumanHandoffCard(
            decisionID: decisionID,
            title: title,
            reason: reason,
            location: location,
            kindLabel: kindLabel,
            target: target,
            state: next,
            canCancel: canCancel,
            canRespond: canRespond,
            expiresAt: expiresAt,
            targetPath: targetPath,
            need: need,
            tabID: tabID
        )
    }
}

/// In-thread usage limit recovery card projected from `request.opened(kind: "usage_limit")` or a
/// post-failure provider-switch withdrawal (`packages/goat2-client/src/usageLimitRecovery.ts:15-42`).
public struct ThreadUsageLimitRecoveryCard: Identifiable, Sendable, Equatable, Hashable {
    /// Host `requestId`, or `nil` when the host withdrew the request after a provider switch on a failed run
    /// (still retryable locally; dismissing hides locally without sending `resolve_request`).
    public let requestID: String?
    public let runID: String?
    public let summary: String
    public let resetAt: String?
    public let resetUnknown: Bool
    public let errorCode: String?
    public let resolutionLabel: String?

    public var id: String {
        if let requestID, !requestID.isEmpty { return requestID }
        if let runID, !runID.isEmpty { return "withdrawn:\(runID)" }
        return "usage-limit:\(summary)"
    }

    public init(
        requestID: String?,
        runID: String? = nil,
        summary: String,
        resetAt: String? = nil,
        resetUnknown: Bool = false,
        errorCode: String? = nil,
        resolutionLabel: String? = nil
    ) {
        self.requestID = requestID
        self.runID = runID
        self.summary = summary
        self.resetAt = resetAt
        self.resetUnknown = resetUnknown
        self.errorCode = errorCode
        self.resolutionLabel = resolutionLabel
    }

    public var isPending: Bool { resolutionLabel == nil }

    public func resolved(_ label: String) -> ThreadUsageLimitRecoveryCard {
        ThreadUsageLimitRecoveryCard(
            requestID: requestID,
            runID: runID,
            summary: summary,
            resetAt: resetAt,
            resetUnknown: resetUnknown,
            errorCode: errorCode,
            resolutionLabel: label
        )
    }
}

/// Lifecycle state of an in-thread proposed plan card (RN `ProposedPlanCard.tsx` + S2-14).
public enum ThreadProposedPlanStatus: String, Sendable, Equatable, Hashable, Codable {
    case pending
    case approved
    case revised
}

/// Actionable proposed plan card projected from `item.completed(type: "proposed_plan")`.
public struct ThreadProposedPlanCard: Sendable, Equatable, Hashable {
    public let planID: String
    /// The plan's own title. Without one the card is named in the app's language each time it is drawn.
    private let ownTitle: String?
    public var title: String { ownTitle ?? GoatL10n.sourceText("Proposed plan") }
    public let markdown: String
    public let status: ThreadProposedPlanStatus

    public init(
        planID: String,
        title: String? = nil,
        markdown: String,
        status: ThreadProposedPlanStatus = .pending
    ) {
        self.planID = planID
        ownTitle = title ?? ThreadProposedPlanText.title(from: markdown)
        self.markdown = markdown
        self.status = status
    }

    public var isPending: Bool { status == .pending }

    public func withStatus(_ next: ThreadProposedPlanStatus) -> ThreadProposedPlanCard {
        ThreadProposedPlanCard(planID: planID, title: ownTitle, markdown: markdown, status: next)
    }
}

/// Canonical wire outcome for `RequestKind::Resend` (`crates/goat2-host-core/src/core/actor/resolve.rs:186`).
public enum ThreadResendOutcome: String, Sendable, Equatable, Hashable {
    case resend = "resend"
    case dropped = "dropped"
}

/// In-thread unconfirmed message resend/drop card hydrated from `checkpoint.fold.openRequests(kind: "resend")` +
/// `checkpoint.fold.heldInputs` and live `request.opened(kind: "resend")` / `request.resolved` lines.
public struct ThreadResendRequestCard: Identifiable, Sendable, Equatable, Hashable {
    public let requestID: String
    public let runID: String?
    public let summary: String
    public let heldInputs: [ThreadQueuedInputSummary]
    public let canRespond: Bool

    public var id: String { requestID }

    public init(
        requestID: String,
        runID: String? = nil,
        summary: String,
        heldInputs: [ThreadQueuedInputSummary] = [],
        canRespond: Bool = true
    ) {
        self.requestID = requestID
        self.runID = runID
        self.summary = summary
        self.heldInputs = heldInputs
        self.canRespond = canRespond
    }
}
