import Foundation

/// In-thread secret request card projected from `request.opened(kind: "secret")` or
/// `item.completed(type: "secret_request")` (RN `SecretRequestCard.tsx`).
public struct ThreadSecretRequestCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let label: String
    public let reason: String
    public let placeholder: String?
    public let requestKind: InboxSecretRequestKind
    public let canRespond: Bool
    public let resolutionLabel: String?

    public init(
        decisionID: String,
        label: String,
        reason: String = "",
        placeholder: String? = nil,
        requestKind: InboxSecretRequestKind = .value,
        canRespond: Bool = true,
        resolutionLabel: String? = nil
    ) {
        self.decisionID = decisionID
        self.label = label
        self.reason = reason
        self.placeholder = placeholder
        self.requestKind = requestKind
        self.canRespond = canRespond
        self.resolutionLabel = resolutionLabel
    }

    public var isPending: Bool { resolutionLabel == nil }

    public func resolved(_ label: String) -> ThreadSecretRequestCard {
        ThreadSecretRequestCard(
            decisionID: decisionID,
            label: self.label,
            reason: reason,
            placeholder: placeholder,
            requestKind: requestKind,
            canRespond: canRespond,
            resolutionLabel: label
        )
    }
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
    public let kindLabel: String
    public let target: InboxHandoffTarget
    public let state: ThreadHumanHandoffState
    public let canCancel: Bool
    public let canRespond: Bool
    public let expiresAt: String?

    public init(
        decisionID: String,
        title: String,
        reason: String = "",
        kindLabel: String = "Handoff",
        target: InboxHandoffTarget = .other,
        state: ThreadHumanHandoffState = .pending,
        canCancel: Bool = true,
        canRespond: Bool = true,
        expiresAt: String? = nil
    ) {
        self.decisionID = decisionID
        self.title = title
        self.reason = reason
        self.kindLabel = kindLabel
        self.target = target
        self.state = state
        self.canCancel = canCancel
        self.canRespond = canRespond
        self.expiresAt = expiresAt
    }

    public var isPending: Bool { state.isPending }

    public var targetMetaLabel: String {
        switch target {
        case .desktop: return "Desktop · \(state.displayLabel)"
        case .browser: return "Browser · \(state.displayLabel)"
        case .other: return "\(kindLabel) · \(state.displayLabel)"
        }
    }

    public func withState(_ next: ThreadHumanHandoffState) -> ThreadHumanHandoffCard {
        ThreadHumanHandoffCard(
            decisionID: decisionID,
            title: title,
            reason: reason,
            kindLabel: kindLabel,
            target: target,
            state: next,
            canCancel: canCancel,
            canRespond: canRespond,
            expiresAt: expiresAt
        )
    }
}

/// In-thread usage limit recovery card projected from `request.opened(kind: "usage_limit")` or
/// a usage-limit provider error (RN `UsageLimitRecoveryCard.tsx`).
public struct ThreadUsageLimitRecoveryCard: Sendable, Equatable, Hashable {
    public let requestID: String
    public let runID: String?
    public let summary: String
    public let resetAt: String?
    public let resetUnknown: Bool
    public let errorCode: String?
    public let resolutionLabel: String?

    public init(
        requestID: String,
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
    public let title: String
    public let markdown: String
    public let status: ThreadProposedPlanStatus

    public init(
        planID: String,
        title: String? = nil,
        markdown: String,
        status: ThreadProposedPlanStatus = .pending
    ) {
        self.planID = planID
        self.title = title ?? ThreadProposedPlanText.title(from: markdown) ?? "Proposed plan"
        self.markdown = markdown
        self.status = status
    }

    public var isPending: Bool { status == .pending }

    public func withStatus(_ next: ThreadProposedPlanStatus) -> ThreadProposedPlanCard {
        ThreadProposedPlanCard(planID: planID, title: title, markdown: markdown, status: next)
    }
}
