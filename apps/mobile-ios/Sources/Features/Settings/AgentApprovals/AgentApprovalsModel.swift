import Foundation
import Observation

public enum ApprovalRowActionStatus: Equatable, Sendable {
    case pending
    case failed
}

public enum StandingApprovalsLoadStatus: Equatable, Sendable {
    case loading
    case ready
    case error
}

/// View model for Settings -> Agent approvals, mirroring `AgentApprovalsMain` & `AgentApprovalsSection.tsx`.
@Observable @MainActor
public final class AgentApprovalsModel {
    private let loadSnapshot: @MainActor () async throws -> SettingsBotConnectorsSnapshot
    private let revokeStandingGrant: @MainActor (String) async throws -> Void
    private let revokeBotAllow: @MainActor (SettingsConnectorBotReadOnlyAllow) async throws -> Void
    private let revokeLeaseHandler: (@MainActor (String) async throws -> Void)?
    private let undoReceiptHandler: (@MainActor (String) async throws -> Void)?
    private let readWaitingCount: @MainActor () -> Int
    public let openInbox: (@MainActor () -> Void)?

    public private(set) var standingStatus: StandingApprovalsLoadStatus = .loading
    public private(set) var standing: [StandingPermissionView] = []
    public var activeLeases: [ScopedTaskLeaseView]
    public var receipts: [ApprovalReceiptView]
    public var remoteMachineID: String?
    public private(set) var leaseActions: [String: ApprovalRowActionStatus] = [:]
    public private(set) var standingActions: [String: ApprovalRowActionStatus] = [:]
    public private(set) var undoActions: [String: ApprovalRowActionStatus] = [:]
    public var showAllReceipts = false

    public var waitingCount: Int { readWaitingCount() }
    public var supportsLeaseRevoke: Bool { revokeLeaseHandler != nil }
    public var supportsReceiptUndo: Bool { undoReceiptHandler != nil }

    public init(
        loadSnapshot: @escaping @MainActor () async throws -> SettingsBotConnectorsSnapshot,
        revokeStandingGrant: @escaping @MainActor (String) async throws -> Void,
        revokeBotAllow: @escaping @MainActor (SettingsConnectorBotReadOnlyAllow) async throws -> Void,
        revokeLease: (@MainActor (String) async throws -> Void)? = nil,
        undoReceipt: (@MainActor (String) async throws -> Void)? = nil,
        waitingCount: @escaping @MainActor () -> Int = { 0 },
        openInbox: (@MainActor () -> Void)? = nil,
        activeLeases: [ScopedTaskLeaseView] = [],
        receipts: [ApprovalReceiptView] = [],
        remoteMachineID: String? = nil,
        initialStanding: [StandingPermissionView]? = nil
    ) {
        self.loadSnapshot = loadSnapshot
        self.revokeStandingGrant = revokeStandingGrant
        self.revokeBotAllow = revokeBotAllow
        self.revokeLeaseHandler = revokeLease
        self.undoReceiptHandler = undoReceipt
        self.readWaitingCount = waitingCount
        self.openInbox = openInbox
        self.activeLeases = activeLeases
        self.receipts = receipts
        self.remoteMachineID = remoteMachineID
        if let initialStanding {
            self.standing = initialStanding
            self.standingStatus = .ready
        }
    }

    public func projection(nowMs: Int64) -> AgentApprovalsProjection {
        AgentApprovalsCore.projectFromState(
            waitingCount: waitingCount,
            activeLeases: activeLeases,
            standing: standing,
            receipts: receipts,
            nowMs: nowMs,
            remoteMachineID: remoteMachineID,
            supportsLeaseRevoke: supportsLeaseRevoke,
            supportsReceiptUndo: supportsReceiptUndo
        )
    }

    public func refresh() async {
        if standing.isEmpty { standingStatus = .loading }
        do {
            let snapshot = try await loadSnapshot()
            apply(snapshot)
        } catch {
            standingStatus = .error
        }
    }

    public func apply(_ snapshot: SettingsBotConnectorsSnapshot) {
        switch snapshot {
        case .noComputer:
            standing = []
            // Never claim "No active approvals" when no computer could be read.
            standingStatus = .error
        case let .available(connectors):
            standing = Self.botAllows(root: [], connectors: connectors, bots: [])
            standingStatus = .ready
        case let .detailed(connectors, bots, grants, _, _, catalog):
            let appNames = Dictionary(connectors.map { ($0.id, $0.displayName) }, uniquingKeysWith: { first, _ in first })
            let grantRows = grants.map { grant in
                StandingPermissionView(
                    grantId: grant.id,
                    app: appNames[grant.connectorID] ?? grant.connectorID,
                    account: grant.accountID,
                    action: grant.action,
                    target: grant.recipientOrTarget.isEmpty ? nil : grant.recipientOrTarget,
                    bot: nil,
                    createdAtMs: grant.createdAtMs,
                    revokeKind: .standingGrant,
                    revokeBotAllow: nil,
                    canRevoke: true
                )
            }
            standing = grantRows + Self.botAllows(root: catalog.botReadOnlyAllows, connectors: connectors, bots: bots)
            standingStatus = .ready
        }
        let validIDs = Set(standing.map(\.grantId))
        standingActions = standingActions.filter { validIDs.contains($0.key) }
    }

    public func updateLeases(_ leases: [ScopedTaskLeaseView]) {
        activeLeases = leases
        let valid = Set(leases.map(\.leaseId))
        leaseActions = leaseActions.filter { valid.contains($0.key) }
    }

    public func updateReceipts(_ next: [ApprovalReceiptView]) {
        receipts = next
        let undoable = Set(next.filter { $0.status == .accepted && $0.undo == .available }.map(\.receiptId))
        undoActions = undoActions.filter { undoable.contains($0.key) }
    }

    public func revokeLease(_ leaseID: String) async {
        guard let handler = revokeLeaseHandler, leaseActions[leaseID] != .pending else { return }
        leaseActions[leaseID] = .pending
        do {
            try await handler(leaseID)
            // untilGone: stay pending until the lease leaves activeLeases.
        } catch {
            leaseActions[leaseID] = .failed
        }
    }

    public func revokeStanding(_ permission: StandingPermissionView) async {
        let id = permission.grantId
        guard standingActions[id] != .pending else { return }
        standingActions[id] = .pending
        do {
            switch permission.revokeKind {
            case .standingGrant:
                try await revokeStandingGrant(permission.grantId)
            case .botReadOnlyAllow:
                guard let target = permission.revokeBotAllow else {
                    standingActions[id] = .failed
                    return
                }
                try await revokeBotAllow(SettingsConnectorBotReadOnlyAllow(
                    botID: target.botId,
                    connectorID: target.connectorId,
                    accountID: target.accountId,
                    toolName: target.toolName
                ))
            }
            // Refresh before clearing pending state so the row leaves cleanly without offering a duplicate tap.
            await refresh()
            standingActions[id] = nil
        } catch {
            standingActions[id] = .failed
        }
    }

    public func undoReceipt(_ receiptID: String) async {
        guard let handler = undoReceiptHandler, undoActions[receiptID] != .pending else { return }
        undoActions[receiptID] = .pending
        do {
            try await handler(receiptID)
            // untilGone: stay pending until the receipt reflects undone.
        } catch {
            undoActions[receiptID] = .failed
        }
    }

    /// Reads the root `botReadOnlyAllows` list first (so allows for uninstalled/unlisted connectors are never hidden),
    /// falling back to connector-nested allows for legacy fixtures.
    private static func botAllows(
        root: [SettingsConnectorBotReadOnlyAllow],
        connectors: [SettingsBotConnector],
        bots: [SettingsConnectorBot]
    ) -> [StandingPermissionView] {
        let appNames = Dictionary(connectors.map { ($0.id, $0.displayName) }, uniquingKeysWith: { first, _ in first })
        let botNames = Dictionary(bots.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let source = root.isEmpty ? connectors.flatMap(\.botReadOnlyAllows) : root
        return source.map { allow in
            let target = BotReadOnlyAllowTarget(
                botId: allow.botID,
                connectorId: allow.connectorID,
                accountId: allow.accountID,
                toolName: allow.toolName
            )
            return StandingPermissionView(
                grantId: "[\"bot\",\"\(allow.botID)\",\"\(allow.connectorID)\",\"\(allow.accountID)\",\"\(allow.toolName)\"]",
                app: appNames[allow.connectorID] ?? allow.connectorID,
                account: allow.accountID,
                action: allow.toolName,
                target: nil,
                bot: botNames[allow.botID] ?? allow.botID,
                createdAtMs: nil,
                revokeKind: .botReadOnlyAllow,
                revokeBotAllow: target,
                canRevoke: true
            )
        }
    }
}
