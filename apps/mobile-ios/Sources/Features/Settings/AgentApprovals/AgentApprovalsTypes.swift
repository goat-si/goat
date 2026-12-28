import Foundation

/// Risk class assigned by the control plane (`R1`..`R4`), mirroring `AgentApprovalsSection.tsx`.
public enum ApprovalRiskClass: String, CaseIterable, Sendable, Equatable, Hashable, Codable {
    case r1 = "R1"
    case r2 = "R2"
    case r3 = "R3"
    case r4 = "R4"

    public var tone: String {
        switch self {
        case .r1, .r2: "muted"
        case .r3: "warn"
        case .r4: "danger"
        }
    }

    public static func parse(_ raw: String?) -> ApprovalRiskClass? {
        guard let normalized = raw?.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() else { return nil }
        return ApprovalRiskClass(rawValue: normalized)
    }
}

public struct SignedDisplayField: Sendable, Equatable, Hashable, Codable {
    public let label: String
    public let value: String

    public init(label: String, value: String) {
        self.label = label
        self.value = value
    }
}

public struct ScopedTaskLeaseView: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { leaseId }
    public let leaseId: String
    public let planHash: String
    public let targetNodes: [String]
    public let riskClass: ApprovalRiskClass
    public let expiresAtMs: Int64
    public let signedDisplayFields: [SignedDisplayField]
    public let unverifiedAgentReason: String?

    public init(
        leaseId: String,
        planHash: String,
        targetNodes: [String],
        riskClass: ApprovalRiskClass,
        expiresAtMs: Int64,
        signedDisplayFields: [SignedDisplayField] = [],
        unverifiedAgentReason: String? = nil
    ) {
        self.leaseId = leaseId
        self.planHash = planHash
        self.targetNodes = targetNodes
        self.riskClass = riskClass
        self.expiresAtMs = expiresAtMs
        self.signedDisplayFields = signedDisplayFields
        self.unverifiedAgentReason = unverifiedAgentReason
    }
}

public struct ProjectedLease: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { leaseId }
    public let leaseId: String
    public let planHash: String
    public let targetNodes: [String]
    public let riskClass: ApprovalRiskClass
    public let riskTone: String
    public let expiresAtMs: Int64
    public let remainingMs: Int64
    public let compactTimeLeft: String
    public let signedDisplayFields: [SignedDisplayField]
    public let unverifiedAgentReason: String?
    public let canRevoke: Bool
}

public enum ApprovalReceiptStatus: String, Sendable, Equatable, Hashable, Codable {
    case accepted
    case rejected
    case unknownOutcome = "unknown_outcome"

    public var tone: String {
        switch self {
        case .accepted: "muted"
        case .rejected: "danger"
        case .unknownOutcome: "warn"
        }
    }
}

public enum ApprovalReceiptUndoState: String, Sendable, Equatable, Hashable, Codable {
    case available
    case undone
}

public struct ApprovalReceiptView: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { receiptId }
    public let receiptId: String
    public let targetNode: String
    public let decidedAtMs: Int64
    public let status: ApprovalReceiptStatus
    public let signedDisplayFields: [SignedDisplayField]
    public let unverifiedAgentReason: String?
    public let undo: ApprovalReceiptUndoState?

    public init(
        receiptId: String,
        targetNode: String,
        decidedAtMs: Int64,
        status: ApprovalReceiptStatus,
        signedDisplayFields: [SignedDisplayField] = [],
        unverifiedAgentReason: String? = nil,
        undo: ApprovalReceiptUndoState? = nil
    ) {
        self.receiptId = receiptId
        self.targetNode = targetNode
        self.decidedAtMs = decidedAtMs
        self.status = status
        self.signedDisplayFields = signedDisplayFields
        self.unverifiedAgentReason = unverifiedAgentReason
        self.undo = undo
    }
}

public struct ProjectedReceipt: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { receiptId }
    public let receiptId: String
    public let targetNode: String
    public let decidedAtMs: Int64
    public let status: ApprovalReceiptStatus
    public let statusTone: String
    public let signedDisplayFields: [SignedDisplayField]
    public let unverifiedAgentReason: String?
    public let undo: ApprovalReceiptUndoState?
    public let canUndo: Bool
}

public enum StandingRevokeKind: String, Sendable, Equatable, Hashable, Codable {
    case standingGrant = "standing_grant"
    case botReadOnlyAllow = "bot_readonly_allow"
}

public struct BotReadOnlyAllowTarget: Sendable, Equatable, Hashable, Codable {
    public let botId: String
    public let connectorId: String
    public let accountId: String
    public let toolName: String

    public init(botId: String, connectorId: String, accountId: String, toolName: String) {
        self.botId = botId
        self.connectorId = connectorId
        self.accountId = accountId
        self.toolName = toolName
    }
}

public struct StandingPermissionView: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { grantId }
    public let grantId: String
    public let app: String
    public let account: String
    public let action: String
    public let target: String?
    public let bot: String?
    public let createdAtMs: Int64?
    public let revokeKind: StandingRevokeKind
    public let revokeBotAllow: BotReadOnlyAllowTarget?
    public let canRevoke: Bool

    public init(
        grantId: String,
        app: String,
        account: String,
        action: String,
        target: String? = nil,
        bot: String? = nil,
        createdAtMs: Int64? = nil,
        revokeKind: StandingRevokeKind = .standingGrant,
        revokeBotAllow: BotReadOnlyAllowTarget? = nil,
        canRevoke: Bool = true
    ) {
        self.grantId = grantId
        self.app = app
        self.account = account
        self.action = action
        self.target = target
        self.bot = bot
        self.createdAtMs = createdAtMs
        self.revokeKind = revokeKind
        self.revokeBotAllow = revokeBotAllow
        self.canRevoke = canRevoke
    }
}

public struct AgentApprovalsProjection: Sendable, Equatable, Hashable, Codable {
    public static let defaultReceiptsShown = 5

    public let waitingCount: Int
    public let activeLeases: [ProjectedLease]
    public let standing: [StandingPermissionView]
    public let receipts: [ProjectedReceipt]
    public let defaultReceiptsShown: Int
    public let isEmptyActive: Bool
    public let isRemoteReadOnly: Bool

    public init(
        waitingCount: Int = 0,
        activeLeases: [ProjectedLease] = [],
        standing: [StandingPermissionView] = [],
        receipts: [ProjectedReceipt] = [],
        defaultReceiptsShown: Int = AgentApprovalsProjection.defaultReceiptsShown,
        isEmptyActive: Bool = true,
        isRemoteReadOnly: Bool = false
    ) {
        self.waitingCount = waitingCount
        self.activeLeases = activeLeases
        self.standing = standing
        self.receipts = receipts
        self.defaultReceiptsShown = defaultReceiptsShown
        self.isEmptyActive = isEmptyActive
        self.isRemoteReadOnly = isRemoteReadOnly
    }
}

public struct HumanApprovalCardView: Sendable, Equatable, Hashable, Codable {
    public static let schemaVersion = "human_approval/1"

    public let schema: String
    public let actionSummary: String
    public let targetHost: String?
    public let scope: String?
    public let riskClass: ApprovalRiskClass?
    public let riskTone: String?
    public let leaseTtlSeconds: Int64?
    public let leaseTtlLabel: String?
    public let safeOrigin: String?
    public let signedDisplayFields: [SignedDisplayField]
    public let unverifiedAgentReason: String?

    public init(
        schema: String = HumanApprovalCardView.schemaVersion,
        actionSummary: String,
        targetHost: String? = nil,
        scope: String? = nil,
        riskClass: ApprovalRiskClass? = nil,
        riskTone: String? = nil,
        leaseTtlSeconds: Int64? = nil,
        leaseTtlLabel: String? = nil,
        safeOrigin: String? = nil,
        signedDisplayFields: [SignedDisplayField] = [],
        unverifiedAgentReason: String? = nil
    ) {
        self.schema = schema
        self.actionSummary = actionSummary
        self.targetHost = targetHost
        self.scope = scope
        self.riskClass = riskClass
        self.riskTone = riskTone ?? riskClass?.tone
        self.leaseTtlSeconds = leaseTtlSeconds
        self.leaseTtlLabel = leaseTtlLabel
        self.safeOrigin = safeOrigin
        self.signedDisplayFields = signedDisplayFields
        self.unverifiedAgentReason = unverifiedAgentReason
    }
}
