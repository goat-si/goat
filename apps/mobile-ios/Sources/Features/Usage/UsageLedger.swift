import Foundation

public enum UsageFleetLedgerStatus: Sendable, Equatable {
    case loading, ready, failed, unsupported
}

public enum UsageMachineLedgerStatus: Sendable, Equatable {
    case reporting, offline, unsupported

    public func notice(name: String) -> String? {
        switch self {
        case .reporting: return nil
        case .offline: return GoatL10n.sourceText("\(name) didn't answer. It may be offline or asleep.")
        case .unsupported: return GoatL10n.sourceText("\(name) runs an older build that doesn't share its usage. Update GOAT there to see it.")
        }
    }
}

public struct UsageMachineLedgerRow: Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var status: UsageMachineLedgerStatus
    public var totals: UsageTotals?

    public init(id: String, name: String, status: UsageMachineLedgerStatus, totals: UsageTotals? = nil) {
        self.id = id
        self.name = name
        self.status = status
        self.totals = totals
    }
}
