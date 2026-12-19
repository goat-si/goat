import Foundation

/// What a machine pill does when tapped (RN pill handlers; each tab owns its pill and calls this rule).
public enum MachinePillAction: Sendable, Equatable {
    /// Open the Machines sheet.
    case openMachines
    /// Push Add Environment (Settings › Add Environment).
    case pairMachine
    /// One named machine on Library: a static chip that does not press.
    case staticChip
}

public enum MachinePillSurface: Sendable, Equatable {
    case bots
    case inbox
    case threads
    case library

    /// Whether this surface's Machines sheet lists "All machines" (BotsTabScreen.tsx:962,
    /// InboxTabScreen.tsx:1605, ThreadListFilters.tsx:464; Library passes false at LibraryTabScreen.tsx:711).
    public var allowsAllMachines: Bool {
        self != .library
    }

    /// Bots, Inbox and Library open Machines when any machine exists, else pair (BotsTabScreen.tsx:768-771,
    /// InboxTabScreen.tsx:914-917, LibraryTabScreen.tsx:274-279). Threads always opens Machines
    /// (ThreadListFilters.tsx:368). Library with at most one machine and a chosen label is a static chip
    /// (LibraryTabScreen.tsx:424-428).
    public func action(machineCount: Int, chosenMachineLabel: String? = nil) -> MachinePillAction {
        switch self {
        case .threads:
            return .openMachines
        case .library:
            if machineCount <= 1 && chosenMachineLabel != nil { return .staticChip }
            return machineCount == 0 ? .pairMachine : .openMachines
        case .bots, .inbox:
            return machineCount == 0 ? .pairMachine : .openMachines
        }
    }
}

extension WorkspaceTab {
    /// The machine pill surface of each tab.
    public var machinePillSurface: MachinePillSurface {
        switch self {
        case .bots: return .bots
        case .threads: return .threads
        case .inbox: return .inbox
        case .library: return .library
        }
    }
}

/// The machine name a tab's pill shows for the shared selection: nil (All machines) when nothing is picked
/// (BotsTabScreen.tsx:617-621, InboxTabScreen.tsx:782-784).
public enum MachinePillSelection {
    public static func name(selectedID: String?, machines: [MachineSummary]) -> String? {
        guard let selectedID else { return nil }
        return machines.first(where: { $0.id == selectedID })?.name ?? selectedID
    }
}
