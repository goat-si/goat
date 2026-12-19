import Foundation

/// What the Machines sheet shows for the tab that opened it.
public struct MachinesSheetConfiguration: Sendable, Equatable {
    public let machines: [FleetMachineSummary]
    public let selectedEnvironmentId: String?
    public let allowAllOption: Bool
    public let preserveOrder: Bool

    /// Library passes its ordered machines with preserveOrder and checks its own machine; the other tabs use the
    /// fleet order, list All machines and check the shared selection (LibraryTabScreen.tsx:705-713,
    /// ThreadListFilters.tsx:458-465, InboxTabScreen.tsx:1599-1605, BotsTabScreen.tsx:959-962).
    public static func make(
        surface: MachinePillSurface,
        machines: [MachineSummary],
        threads: [ThreadSummary],
        sharedSelection: String?,
        librarySelection: String?,
        activeMachineID: String?
    ) -> MachinesSheetConfiguration {
        let fleet = FleetMachineSummary.fleet(from: machines, threads: threads)
        guard surface == .library else {
            return MachinesSheetConfiguration(
                machines: fleet, selectedEnvironmentId: sharedSelection, allowAllOption: true, preserveOrder: false
            )
        }
        return MachinesSheetConfiguration(
            machines: FleetModel.libraryOrder(fleet),
            selectedEnvironmentId: librarySelection ?? activeMachineID,
            allowAllOption: false,
            preserveOrder: true
        )
    }
}

extension FleetModel {
    /// Library's machine order (LibraryTabScreen.tsx:162-169): online or connecting first, then Needs you ->
    /// online -> other -> error, then name and id. RN also orders by latest activity, which the native machine
    /// summary does not carry yet.
    public static func libraryOrder(_ machines: [FleetMachineSummary]) -> [FleetMachineSummary] {
        machines.sorted { left, right in
            let leftOnline = isOnline(left), rightOnline = isOnline(right)
            if leftOnline != rightOnline { return leftOnline }
            let rankDiff = sortRank(left) - sortRank(right)
            if rankDiff != 0 { return rankDiff < 0 }
            let byName = left.label.localizedStandardCompare(right.label)
            if byName != .orderedSame { return byName == .orderedAscending }
            return left.environmentId < right.environmentId
        }
    }
}
